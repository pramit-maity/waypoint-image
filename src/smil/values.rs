//! Parse once. Only emit validated commands, numbers and closed sets of keywords.
use super::{Error, Result, invalid, number};
use kurbo::{BezPath, PathEl, Rect, Shape};
use resvg::usvg::roxmltree::Node;
use std::fmt::Write;

pub(super) fn property(name: &str) -> bool {
    matches!(
        name,
        "x" | "y"
            | "x1"
            | "x2"
            | "y1"
            | "y2"
            | "cx"
            | "cy"
            | "r"
            | "rx"
            | "ry"
            | "fx"
            | "fy"
            | "fr"
            | "width"
            | "height"
            | "d"
            | "points"
            | "transform"
            | "gradientTransform"
            | "patternTransform"
            | "opacity"
            | "fill"
            | "stroke"
            | "fill-opacity"
            | "stroke-opacity"
            | "color"
            | "stroke-width"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stroke-miterlimit"
            | "stop-color"
            | "stop-opacity"
            | "offset"
            | "flood-color"
            | "flood-opacity"
            | "font-size"
            | "letter-spacing"
            | "word-spacing"
            | "visibility"
            | "display"
            | "stdDeviation"
            | "dx"
            | "dy"
            | "baseFrequency"
            | "scale"
            | "startOffset"
            | "pathLength"
    )
}
pub(super) fn initial(name: &str) -> &'static str {
    match name {
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity" | "flood-opacity"
        | "stroke-width" => "1",
        "fill" | "color" | "stop-color" | "flood-color" => "black",
        "transform" | "gradientTransform" | "patternTransform" | "stroke" | "stroke-dasharray" => {
            "none"
        }
        "visibility" => "visible",
        "display" => "inline",
        "font-size" => "16",
        _ => "0",
    }
}
fn quantity(s: &str) -> Result<(f64, bool)> {
    if let Some(n) = s.strip_suffix('%') {
        return Ok((number(n)?, true));
    }
    Ok((number(s.strip_suffix("px").unwrap_or(s))?, false))
}
pub(super) fn angle(s: &str) -> Result<f64> {
    for (suffix, f) in [
        ("deg", 1.),
        ("grad", 0.9),
        ("rad", 180. / std::f64::consts::PI),
        ("turn", 360.),
        ("", 1.),
    ] {
        if let Some(n) = s.strip_suffix(suffix) {
            return Ok(number(n)? * f);
        }
    }
    Err(invalid("invalid angle"))
}
pub(super) fn list(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|x| !x.is_empty())
}
pub(super) fn bounds(n: Node<'_, '_>, fill: bool) -> Rect {
    let num = |key| {
        n.attribute(key)
            .and_then(|v| quantity(v).ok())
            .map_or(0., |v| v.0)
    };
    if fill {
        let (x, y) = (num("x"), num("y"));
        match n.tag_name().name() {
            "g" => {
                // Include static child transforms. Bound the geometry walk even
                // if a group contains many deeply nested subgroups.
                let mut group: Option<Rect> = None;
                for child in n.descendants().skip(1).take(4096).filter(|v| {
                    v.is_element()
                        && matches!(
                            v.tag_name().name(),
                            "rect"
                                | "image"
                                | "circle"
                                | "ellipse"
                                | "path"
                                | "line"
                                | "polygon"
                                | "polyline"
                        )
                }) {
                    let mut matrix = kurbo::Affine::IDENTITY;
                    for item in child.ancestors().take_while(|v| *v != n).take(32) {
                        if let Some(t) = item
                            .attribute("transform")
                            .and_then(|s| s.parse::<svgtypes::Transform>().ok())
                        {
                            matrix = kurbo::Affine::new([t.a, t.b, t.c, t.d, t.e, t.f]) * matrix;
                        }
                    }
                    let bbox = matrix.transform_rect_bbox(bounds(child, true));
                    if bbox.is_finite() {
                        group = Some(group.map_or(bbox, |g| g.union(bbox)))
                    }
                }
                if let Some(g) = group {
                    return g;
                }
            }
            "line" => return Rect::from_points((num("x1"), num("y1")), (num("x2"), num("y2"))),
            "polygon" | "polyline" => {
                let mut points = list(n.attribute("points").unwrap_or(""))
                    .take(8192)
                    .map(number);
                if let (Some(Ok(x)), Some(Ok(y))) = (points.next(), points.next()) {
                    let mut bbox = Rect::new(x, y, x, y);
                    while let (Some(Ok(x)), Some(Ok(y))) = (points.next(), points.next()) {
                        bbox = bbox.union_pt((x, y));
                    }
                    return bbox;
                }
            }
            "rect" | "image" | "use" => {
                return Rect::new(x, y, x + num("width"), y + num("height"));
            }
            "ellipse" | "circle" => {
                let (cx, cy) = (num("cx"), num("cy"));
                let (rx, ry) = if n.has_tag_name("circle") {
                    (num("r"), num("r"))
                } else {
                    (num("rx"), num("ry"))
                };
                return Rect::new(cx - rx, cy - ry, cx + rx, cy + ry);
            }
            "path" => {
                if let Some(d) = n.attribute("d").filter(|d| d.len() <= 65536)
                    && let Ok(path) = BezPath::from_svg(d)
                    && path.is_finite()
                {
                    return path.bounding_box();
                }
            }
            _ => {}
        }
    }
    let root = n.document().root_element();
    if let Some(v) = root
        .attribute("viewBox")
        .and_then(|v| v.parse::<svgtypes::ViewBox>().ok())
    {
        return Rect::new(v.x, v.y, v.x + v.w, v.y + v.h);
    }
    let size = |name, default| {
        root.attribute(name)
            .and_then(|x| quantity(x).ok())
            .map_or(default, |q| q.0)
    };
    Rect::new(0., 0., size("width", 300.), size("height", 150.))
}
pub(super) fn origin(s: &str, b: Rect) -> Option<(f64, f64)> {
    let mut tokens = s.split_whitespace();
    let mut x = tokens.next()?;
    let mut y = tokens.next().unwrap_or("center");
    if matches!(x, "top" | "bottom") || matches!(y, "left" | "right") {
        std::mem::swap(&mut x, &mut y)
    }
    fn pos(s: &str, a: f64, len: f64) -> Option<f64> {
        let v = match s {
            "center" => len / 2.,
            "left" | "top" => 0.,
            "right" | "bottom" => len,
            _ => {
                let (n, p) = quantity(s).ok()?;
                if p { n * len / 100. } else { n }
            }
        };
        Some(a + v)
    }
    Some((pos(x, b.x0, b.width())?, pos(y, b.y0, b.height())?))
}

#[derive(Clone, PartialEq, Debug)]
enum Form {
    Color,
    Numbers(Vec<bool>),
    Path(Vec<char>),
    Transform(Vec<(&'static str, usize)>),
    Keyword(&'static str),
}
#[derive(Clone, Debug)]
pub(super) struct Value {
    form: Form,
    pub data: Vec<f64>,
}
impl Value {
    fn path(text: &str) -> Result<Self> {
        let d = if let Some(s) = text.strip_prefix("path(").and_then(|s| s.strip_suffix(')')) {
            s.trim().trim_matches(['\'', '"'])
        } else {
            text
        };
        if d.len() > 65536 {
            return Err(Error::Limit("SVG morph length"));
        }
        let path = BezPath::from_svg(d).map_err(invalid)?;
        if !path.is_finite() || path.elements().len() > 4096 || path.elements().is_empty() {
            return Err(invalid("invalid SVG morph path"));
        }
        let mut data = Vec::new();
        let mut ops = Vec::new();
        for e in path.elements() {
            ops.push(match e {
                PathEl::MoveTo(p) => {
                    data.extend([p.x, p.y]);
                    'M'
                }
                PathEl::LineTo(p) => {
                    data.extend([p.x, p.y]);
                    'L'
                }
                PathEl::QuadTo(p, q) => {
                    data.extend([p.x, p.y, q.x, q.y]);
                    'Q'
                }
                PathEl::CurveTo(p, q, r) => {
                    data.extend([p.x, p.y, q.x, q.y, r.x, r.y]);
                    'C'
                }
                PathEl::ClosePath => 'Z',
            });
        }
        if data.iter().any(|v| v.abs() > 1e9) {
            return Err(invalid("SVG morph coordinate"));
        }
        Ok(Self {
            form: Form::Path(ops),
            data,
        })
    }
    pub fn transform(s: &str, b: Rect) -> Result<Self> {
        let mut rest = s.trim();
        let mut data = Vec::new();
        let mut ops = Vec::new();
        if rest == "none" {
            rest = ""
        }
        while !rest.is_empty() {
            if ops.len() >= 32 {
                return Err(Error::Limit("SVG transform list"));
            }
            let (name, tail) = rest
                .split_once('(')
                .ok_or_else(|| invalid("expected transform function"))?;
            let (params, tail) = tail
                .split_once(')')
                .ok_or_else(|| invalid("incomplete transform"))?;
            rest = tail.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
            let args = list(params).take(7).collect::<Vec<_>>();
            let start = data.len();
            let length = |s: &str, basis: f64| -> Result<f64> {
                let (n, p) = quantity(s)?;
                Ok(if p { n * basis / 100. } else { n })
            };
            let f = match (name.trim(), args.as_slice()) {
                ("translate" | "translateX", [x]) => {
                    data.extend([length(x, b.width())?, 0.]);
                    "translate"
                }
                ("translateY", [y]) => {
                    data.extend([0., length(y, b.height())?]);
                    "translate"
                }
                ("translate", [x, y]) | ("translate3d", [x, y, "0" | "0px"]) => {
                    data.extend([length(x, b.width())?, length(y, b.height())?]);
                    "translate"
                }
                ("rotate" | "rotateZ", [a]) => {
                    data.push(angle(a)?);
                    "rotate"
                }
                ("rotate", [a, x, y]) => {
                    data.extend([angle(a)?, number(x)?, number(y)?]);
                    "rotate"
                }
                ("scale", [x]) => {
                    data.extend([number(x)?; 2]);
                    "scale"
                }
                ("scale", [x, y]) => {
                    data.extend([number(x)?, number(y)?]);
                    "scale"
                }
                ("scaleX", [x]) => {
                    data.extend([number(x)?, 1.]);
                    "scale"
                }
                ("scaleY", [y]) => {
                    data.extend([1., number(y)?]);
                    "scale"
                }
                ("skewX", [a]) => {
                    data.push(angle(a)?);
                    "skewX"
                }
                ("skewY", [a]) => {
                    data.push(angle(a)?);
                    "skewY"
                }
                ("matrix", [_, _, _, _, _, _]) => {
                    for x in args {
                        data.push(number(x)?)
                    }
                    "matrix"
                }
                _ => return Err(invalid("unsupported transform function or arity")),
            };
            ops.push((f, data.len() - start));
        }
        Ok(Self {
            form: Form::Transform(ops),
            data,
        })
    }
    pub fn css(
        prop: &str,
        text: &str,
        b: Rect,
        motion: Option<&crate::motion::Motion>,
    ) -> Result<Self> {
        if matches!(prop, "translate" | "rotate" | "scale") {
            if text == "none" {
                return Self::transform(text, b);
            }
            if text.contains(['(', ')']) {
                return Err(invalid("invalid individual transform"));
            }
            return Self::transform(&format!("{prop}({text})"), b);
        }
        if prop == "offset-distance" {
            let m = motion.ok_or_else(|| invalid("missing CSS motion path"))?;
            let (n, percent) = quantity(text)?;
            let t = if percent { n / 100. } else { n / m.length() };
            return Ok(Self {
                form: Form::Numbers(vec![false]),
                data: vec![t],
            });
        }
        Self::parse(prop, text, b)
    }
    pub fn parse(prop: &str, text: &str, b: Rect) -> Result<Self> {
        let s = text.trim();
        if s.len() > 65536 {
            return Err(Error::Limit("SVG keyframe value"));
        }
        match prop {
            "transform" | "gradientTransform" | "patternTransform" => return Self::transform(s, b),
            "d" => return Self::path(s),
            "fill" | "stroke" | "color" | "stop-color" | "flood-color" if s != "none" => {
                let c = s.parse::<svgtypes::Color>().map_err(invalid)?;
                let a = f64::from(c.alpha) / 255.;
                return Ok(Self {
                    form: Form::Color,
                    data: vec![
                        f64::from(c.red) * a,
                        f64::from(c.green) * a,
                        f64::from(c.blue) * a,
                        a,
                    ],
                });
            }
            _ => {}
        }
        for keyword in ["none", "visible", "hidden", "collapse", "inline", "block"] {
            if keyword == s {
                return Ok(Self {
                    form: Form::Keyword(keyword),
                    data: vec![],
                });
            }
        }
        let mut data = Vec::new();
        let mut units = Vec::new();
        for part in list(s) {
            if data.len() >= 8192 {
                return Err(Error::Limit("SVG numeric list"));
            }
            let (n, p) = quantity(part)?;
            if p && (prop.ends_with("opacity") || prop == "offset") {
                data.push(n / 100.);
                units.push(false)
            } else {
                data.push(n);
                units.push(p)
            }
        }
        if data.is_empty() || prop == "points" && !data.len().is_multiple_of(2) {
            return Err(invalid("invalid numeric list"));
        }
        Ok(Self {
            form: Form::Numbers(units),
            data,
        })
    }
    fn identity(&self) -> Self {
        let mut result = self.clone();
        result.data.fill(0.);
        if let Form::Transform(ops) = &self.form {
            let mut i = 0;
            for &(op, n) in ops {
                match op {
                    "scale" => result.data[i..i + n].fill(1.),
                    "matrix" => {
                        result.data[i] = 1.;
                        result.data[i + 3] = 1.;
                    }
                    "rotate" if n == 3 => {
                        result.data[i + 1..i + 3].copy_from_slice(&self.data[i + 1..i + 3])
                    }
                    _ => {}
                }
                i += n;
            }
        }
        result
    }
    pub fn normalize(values: &mut [Self]) {
        if let Some(v) = values
            .iter()
            .find(|v| matches!(&v.form,Form::Transform(t) if !t.is_empty()))
        {
            let id = v.identity();
            for v in values.iter_mut() {
                if matches!(&v.form,Form::Transform(t) if t.is_empty()) {
                    *v = id.clone()
                }
            }
        }
        // Unitless zero can be interpolated with percentages.
        if values.iter().all(|v| matches!(v.form, Form::Numbers(_))) {
            let len = values[0].data.len();
            if values.iter().all(|v| v.data.len() == len) {
                for i in 0..len {
                    let unit = values.iter().find_map(|v| match &v.form {
                        Form::Numbers(u) if v.data[i] != 0. => Some(u[i]),
                        _ => None,
                    });
                    if let Some(unit) = unit {
                        for v in values.iter_mut() {
                            if v.data[i] == 0.
                                && let Form::Numbers(u) = &mut v.form
                            {
                                u[i] = unit
                            }
                        }
                    }
                }
            }
        }
    }
    pub fn distance(&self, other: &Self) -> f64 {
        self.data
            .iter()
            .zip(&other.data)
            .map(|(a, b)| (b - a).powi(2))
            .sum::<f64>()
            .sqrt()
    }
    pub fn add(&mut self, other: &Self, factor: f64) -> Result<()> {
        if self.form != other.form {
            return Err(invalid("incompatible additive values"));
        }
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            *a += factor * b
        }
        Ok(())
    }
    pub fn mix(&self, other: &Self, t: f64) -> Self {
        if self.form != other.form {
            return if t < 0.5 { self } else { other }.clone();
        }
        let mut value = self.clone();
        for (x, y) in value.data.iter_mut().zip(&other.data) {
            *x += (*y - *x) * t
        }
        value
    }
    pub fn render(&self) -> String {
        let mut s = String::new();
        let mut numbers = self.data.iter();
        match &self.form {
            Form::Color => {
                let a = self.data[3].clamp(0., 1.);
                for n in &self.data[..3] {
                    let _ = write!(s, "{:02x}", (n / a).round() as u8);
                }
                if a < 1. {
                    let _ = write!(s, "{:02x}", (a * 255.).round() as u8);
                }
                s.insert(0, '#');
            }
            Form::Keyword(text) => s.push_str(text),
            Form::Numbers(units) => {
                for (n, percent) in numbers.zip(units) {
                    if !s.is_empty() {
                        s.push(' ')
                    }
                    let _ = write!(s, "{n}");
                    if *percent {
                        s.push('%')
                    }
                }
            }
            Form::Transform(ops) => {
                for &(op, n) in ops {
                    if !s.is_empty() {
                        s.push(' ')
                    }
                    let _ = write!(s, "{op}(");
                    for (i, x) in numbers.by_ref().take(n).enumerate() {
                        if i > 0 {
                            s.push(' ')
                        }
                        let _ = write!(s, "{x}");
                    }
                    s.push(')');
                }
            }
            Form::Path(ops) => {
                for &op in ops {
                    s.push(op);
                    let n = match op {
                        'Z' => 0,
                        'Q' => 4,
                        'C' => 6,
                        _ => 2,
                    };
                    for x in numbers.by_ref().take(n) {
                        let _ = write!(s, " {x}");
                    }
                }
            }
        }
        s
    }
}
