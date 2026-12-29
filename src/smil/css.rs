//! CSS animations for image documents. The original rasterizer still paints
//! static presentation styles. Remove keyframes and resolve media before paint.
use super::{
    BTreeMap, Document, Easing, Error, Node, Range, Result, Timing, Track, Value, bounds, clock,
    initial, invalid, number, property, values,
};
use simplecss::{AttributeOperator, Element, PseudoClass, Selector};

struct Target<'a, 'i>(Node<'a, 'i>);
impl Element for Target<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Target)
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Target)
    }
    fn has_local_name(&self, name: &str) -> bool {
        self.0.has_tag_name(name)
    }
    fn attribute_matches(&self, name: &str, op: AttributeOperator<'_>) -> bool {
        self.0.attribute(name).is_some_and(|s| op.matches(s))
    }
    fn pseudo_class_matches(&self, class: PseudoClass<'_>) -> bool {
        matches!(class, PseudoClass::FirstChild) && self.0.prev_sibling_element().is_none()
    }
}

// Split only at top level, preserving quoted paths, timing functions and lists.
fn split(text: &str, delim: char) -> Vec<&str> {
    let mut level = 0usize;
    let mut quote = None;
    let mut escaped = false;
    text.split(|c: char| {
        if escaped {
            escaped = false;
            return false;
        }
        if c == '\\' {
            escaped = true;
            return false;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None
            }
            return false;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' => level += 1,
            ')' | ']' => level = level.saturating_sub(1),
            _ if level == 0 && (c == delim || delim == ' ' && c.is_ascii_whitespace()) => {
                return true;
            }
            _ => {}
        }
        false
    })
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .collect()
}
fn blocks(text: &str) -> Result<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    let (mut start, mut body, mut depth) = (0, 0, 0);
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            ';' if depth == 0 => start = i + 1,
            '{' => {
                if depth == 0 {
                    body = i + 1
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    if out.len() >= 4096 {
                        return Err(Error::Limit("CSS animation blocks"));
                    }
                    out.push((text[start..body - 1].trim(), text[body..i].trim()));
                    start = i + 1;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
fn uncomment(text: &str) -> String {
    let mut rest = text;
    let mut out = String::new();
    while let Some((prefix, t)) = rest.split_once("/*") {
        out.push_str(prefix);
        out.push(' ');
        let Some((_, suffix)) = t.split_once("*/") else {
            return out;
        };
        rest = suffix;
    }
    out.push_str(rest);
    out
}
#[derive(Clone, Copy)]
struct Decl<'a> {
    key: &'a str,
    value: &'a str,
    important: bool,
}
fn declarations(body: &str) -> Vec<Decl<'_>> {
    split(body, ';')
        .into_iter()
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            let v = v.trim();
            let important = v.ends_with("!important");
            let value = v.trim_end_matches("!important").trim();
            (!value.is_empty()).then_some(Decl {
                key: k.trim(),
                value,
                important,
            })
        })
        .collect()
}
struct Rule<'a> {
    selector: Selector<'a>,
    decls: Vec<Decl<'a>>,
}
#[derive(Default)]
struct Sheet<'a> {
    rules: Vec<Rule<'a>>,
    frames: BTreeMap<&'a str, Vec<(f64, Vec<Decl<'a>>)>>,
    root: Vec<Decl<'a>>,
    size: usize,
}
impl<'a> Sheet<'a> {
    fn read(&mut self, text: &'a str, reduce: bool, depth: u8) -> Result<String> {
        if depth > 8 {
            return Err(Error::Limit("CSS media nesting"));
        }
        let mut ordinary = String::new();
        for (head, body) in blocks(text)? {
            if let Some(name) = head
                .strip_prefix("@keyframes ")
                .or_else(|| head.strip_prefix("@-webkit-keyframes "))
            {
                let mut frames = Vec::new();
                for (stops, decl) in blocks(body)? {
                    let values = declarations(decl);
                    for stop in split(stops, ',') {
                        let offset = match stop {
                            "from" => 0.,
                            "to" => 1.,
                            _ => match stop.strip_suffix('%').and_then(|s| number(s).ok()) {
                                Some(v) if (0.0..=100.).contains(&v) => v / 100.,
                                _ => continue,
                            },
                        };
                        self.size += values.len() + 1;
                        if frames.len() >= 1024 || self.size > 65536 {
                            return Err(Error::Limit("CSS keyframes"));
                        }
                        frames.push((offset, values.clone()));
                    }
                }
                frames.sort_by(|a, b| a.0.total_cmp(&b.0));
                self.frames.insert(unquote(name), frames);
            } else if let Some(query) = head.strip_prefix("@media") {
                let q = query.split_whitespace().collect::<String>();
                if q == "all"
                    || q == "screen"
                    || q == if reduce {
                        "(prefers-reduced-motion:reduce)"
                    } else {
                        "(prefers-reduced-motion:no-preference)"
                    }
                    || q == "(prefers-reduced-motion)" && reduce
                {
                    ordinary.push_str(&self.read(body, reduce, depth + 1)?);
                }
            } else if !head.starts_with('@') {
                let decls = declarations(body);
                for sel in split(head, ',') {
                    self.size += decls.len() + 1;
                    if self.size > 65536 || self.rules.len() >= 2048 || sel.len() > 1024 {
                        return Err(Error::Limit("CSS animation selectors"));
                    }
                    if sel == ":root" {
                        self.root.extend_from_slice(&decls)
                    } else if let Some(selector) = Selector::parse(sel) {
                        self.rules.push(Rule {
                            selector,
                            decls: decls.clone(),
                        });
                    }
                }
                ordinary.push_str(&format!("{head}{{{body}}}\n"));
            }
        }
        Ok(ordinary)
    }
}
fn unquote(s: &str) -> &str {
    s.trim().trim_matches(['"', '\''])
}

type Style<'a> = BTreeMap<&'a str, &'a str>;
fn resolve(text: &str, style: &Style<'_>) -> Option<String> {
    let mut value = text.to_owned();
    for _ in 0..16 {
        let Some(i) = value.rfind("var(") else {
            return Some(value);
        };
        let j = value[i..].find(')')? + i;
        let inner = &value[i + 4..j];
        let (k, fallback) = inner
            .split_once(',')
            .map_or((inner, None), |(k, v)| (k, Some(v.trim())));
        let sub = style.get(k.trim()).copied().or(fallback)?.to_owned();
        if sub.len() + value.len() > 65536 {
            return None;
        }
        value.replace_range(i..=j, &sub);
    }
    None
}
const FIELDS: [&str; 8] = [
    "animation-name",
    "animation-duration",
    "animation-delay",
    "animation-iteration-count",
    "animation-direction",
    "animation-fill-mode",
    "animation-play-state",
    "animation-timing-function",
];
const DEFAULTS: [&str; 8] = ["none", "0s", "0s", "1", "normal", "none", "running", "ease"];
fn shorthand(s: &str) -> [&str; 8] {
    let mut fields = DEFAULTS;
    let mut time = 1;
    for t in split(s, ' ') {
        let index = match t {
            "infinite" => 3,
            "alternate" | "reverse" | "normal" | "alternate-reverse" => 4,
            "none" | "both" | "forwards" | "backwards" => 5,
            "running" | "paused" => 6,
            _ if t.ends_with('s') && clock(t).is_ok() && time <= 2 => {
                time += 1;
                time - 1
            }
            _ if number(t).is_ok() => 3,
            _ if Easing::parse(t).is_some() => 7,
            _ => 0,
        };
        fields[index] = t;
    }
    fields
}
fn animations(style: &Style<'_>) -> Result<Vec<[String; 8]>> {
    let base = style
        .get("animation")
        .and_then(|v| resolve(v, style))
        .unwrap_or_default();
    let parts = split(&base, ',');
    if parts.len() > 64 {
        return Err(Error::Limit("CSS animation list"));
    }
    let short: Vec<_> = parts.into_iter().map(shorthand).collect();
    let longs = FIELDS.map(|k| {
        style
            .get(k)
            .and_then(|s| resolve(s, style))
            .unwrap_or_default()
    });
    let lists = longs.each_ref().map(|s| split(s, ','));
    let n = if lists[0].is_empty() {
        short.len()
    } else {
        lists[0].len()
    };
    if n > 64 {
        return Err(Error::Limit("CSS animation names"));
    }
    Ok((0..n)
        .map(|i| {
            std::array::from_fn(|j| {
                let v = &lists[j];
                if !v.is_empty() {
                    v[i % v.len()]
                } else if !short.is_empty() {
                    short[i % short.len()][j]
                } else {
                    DEFAULTS[j]
                }
                .to_owned()
            })
        })
        .collect())
}
fn timing(fields: &[String; 8]) -> Option<Timing> {
    let duration = clock(&fields[1]).ok()?;
    let start = clock(&fields[2]).ok()?;
    let count = match fields[3].as_str() {
        "infinite" => f64::INFINITY,
        n => number(n).ok()?,
    };
    if count < 0. || duration < 0. {
        return None;
    }
    let active = if duration == 0. { 0. } else { duration * count };
    Some(Timing {
        start,
        duration,
        active,
        backwards: matches!(fields[5].as_str(), "backwards" | "both"),
        forwards: matches!(fields[5].as_str(), "forwards" | "both"),
        reverse: matches!(fields[4].as_str(), "reverse" | "alternate-reverse"),
        alternate: matches!(fields[4].as_str(), "alternate" | "alternate-reverse"),
        paused: fields[6] == "paused",
    })
}

fn offset_path(style: &Style<'_>) -> Option<crate::motion::Motion> {
    let path = style
        .get("offset-path")?
        .strip_prefix("path(")?
        .strip_suffix(')')?;
    let rotate = style.get("offset-rotate").copied().unwrap_or("auto");
    let mut tangent = false;
    let mut angle = 0.;
    for word in rotate.split_whitespace() {
        match word {
            "auto" => tangent = true,
            "reverse" => {
                tangent = true;
                angle += 180.;
            }
            _ => angle += values::angle(word).ok()?,
        }
    }
    crate::motion::Motion::from_path(unquote(path), tangent, angle).ok()
}
pub(super) fn compile<'a, 'i>(
    doc: &'a Document<'i>,
    reduce: bool,
    edits: &mut Vec<(Range<usize>, String)>,
    tracks: &mut Vec<Track<'a, 'i>>,
) -> Result<()> {
    if !doc.input_text().contains("@keyframes")
        && !doc.input_text().contains("@-webkit-keyframes")
        && !doc.input_text().contains("@media")
    {
        return Ok(());
    }
    let mut sheets = Vec::new();
    let mut bytes = 0;
    for n in doc.descendants().filter(|n| n.has_tag_name("style")) {
        if n.children().any(|c| c.is_element()) {
            return Err(invalid("nested SVG style markup"));
        }
        let text = n
            .children()
            .filter(|c| c.is_text())
            .filter_map(|c| c.text())
            .collect::<String>();
        bytes += text.len();
        if bytes > 1 << 20 {
            return Err(Error::Limit("CSS animation stylesheet"));
        }
        sheets.push((n.range(), uncomment(&text)));
    }
    let mut sheet = Sheet::default();
    for (range, text) in &sheets {
        let plain = sheet.read(text, reduce, 0)?;
        let escaped = plain
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        edits.push((range.clone(), format!("<style>{escaped}</style>")));
    }
    if sheet.frames.is_empty() {
        return Ok(());
    }
    sheet.rules.sort_by_key(|r| r.selector.specificity());
    let mut cost = 0usize;
    let mut samples = 0usize;
    for node in doc.descendants().filter(|n| {
        n.is_element()
            && !matches!(
                n.tag_name().name(),
                "style" | "animate" | "set" | "animateMotion" | "animateTransform" | "animateColor"
            )
    }) {
        cost += sheet.rules.len() + sheet.root.len();
        if cost > 2_000_000 {
            return Err(Error::Limit("CSS selector comparisons"));
        }
        let mut decls: Vec<_> = sheet
            .root
            .iter()
            .filter(|d| d.key.starts_with("--"))
            .copied()
            .collect();
        for rule in &sheet.rules {
            if rule.selector.matches(&Target(node)) {
                cost += rule.decls.len();
                decls.extend_from_slice(&rule.decls);
            }
        }
        decls.extend(declarations(node.attribute("style").unwrap_or("")));
        if !decls.iter().any(|d| d.key.starts_with("animation")) {
            continue;
        }
        let mut style = Style::new();
        let mut locked = std::collections::BTreeSet::new();
        for priority in [false, true] {
            for decl in decls.iter().filter(|d| d.important == priority) {
                if decl.key == "animation" {
                    for k in FIELDS {
                        style.remove(k);
                    }
                }
                style.insert(decl.key, decl.value);
                if priority {
                    locked.insert(decl.key);
                }
            }
        }
        let fill_box = style.get("transform-box") == Some(&"fill-box");
        let b = bounds(node, fill_box);
        let pivot = style
            .get("transform-origin")
            .copied()
            .or_else(|| node.attribute("transform-origin"))
            .or(if fill_box { Some("0 0") } else { None })
            .and_then(|s| values::origin(s, b));
        for fields in animations(&style)? {
            let name = unquote(&fields[0]);
            if name == "none" {
                continue;
            }
            let Some(frames) = sheet.frames.get(name) else {
                continue;
            };
            let Some(timing) = timing(&fields) else {
                continue;
            };
            let Some(default) = Easing::parse(&fields[7]) else {
                continue;
            };
            let mut route = if frames
                .iter()
                .any(|(_, v)| v.iter().any(|d| d.key == "offset-distance"))
            {
                offset_path(&style)
            } else {
                None
            };
            let mut groups: BTreeMap<&str, Vec<(f64, Value, Easing)>> = BTreeMap::new();
            for (offset, decls) in frames {
                let ease = decls
                    .iter()
                    .rev()
                    .find(|d| d.key == "animation-timing-function")
                    .and_then(|d| Easing::parse(d.value))
                    .unwrap_or_else(|| default.clone());
                cost += decls.len() + 1;
                if cost > 2_000_000 {
                    return Err(Error::Limit("CSS animation declarations"));
                }
                for d in decls {
                    if d.important
                        || locked.contains(d.key)
                        || !(property(d.key)
                            || matches!(d.key, "translate" | "rotate" | "offset-distance"))
                    {
                        continue;
                    }
                    let Some(text) = resolve(d.value, &style) else {
                        continue;
                    };
                    samples += text.len() + 1;
                    if samples > 1 << 20 {
                        return Err(Error::Limit("CSS animation keyframe bytes"));
                    }
                    let Ok(value) = Value::css(d.key, &text, b, route.as_ref()) else {
                        continue;
                    };
                    let group = groups.entry(d.key).or_default();
                    if group.last().is_some_and(|v| v.0 == *offset) {
                        group.pop();
                    }
                    group.push((*offset, value, ease.clone()));
                }
            }
            for (prop, mut stops) in groups {
                if tracks.len() >= 256 {
                    return Err(Error::Limit("CSS animation tracks"));
                }
                if stops[0].0 > 0. || stops.last().unwrap().0 < 1. {
                    let raw = style
                        .get(prop)
                        .copied()
                        .or_else(|| node.attribute(prop))
                        .unwrap_or_else(|| {
                            if matches!(prop, "rotate" | "translate" | "scale") {
                                "none"
                            } else {
                                initial(prop)
                            }
                        });
                    let Some(raw) = resolve(raw, &style) else {
                        continue;
                    };
                    let Ok(base) = Value::css(prop, &raw, b, route.as_ref()) else {
                        continue;
                    };
                    if stops[0].0 > 0. {
                        stops.insert(0, (0., base.clone(), default.clone()))
                    }
                    if stops.last().unwrap().0 < 1. {
                        stops.push((1., base, default.clone()))
                    }
                }
                let (mut keys, mut vals, mut easing) = (Vec::new(), Vec::new(), Vec::new());
                for (k, v, e) in stops {
                    keys.push(k);
                    vals.push(v);
                    easing.push(e);
                }
                Value::normalize(&mut vals);
                tracks.push(Track {
                    node,
                    prop: if matches!(prop, "rotate" | "translate" | "scale") {
                        format!("css-{prop}")
                    } else {
                        prop.to_owned()
                    },
                    timing,
                    keys,
                    values: vals,
                    easing,
                    pivot: match prop {
                        "transform" | "rotate" | "translate" | "scale" => pivot,
                        "offset-distance" => style
                            .get("offset-anchor")
                            .and_then(|s| values::origin(s, b))
                            .or(pivot),
                        _ => None,
                    },
                    motion: if prop == "offset-distance" {
                        route.take()
                    } else {
                        None
                    },
                    additive: false,
                    accumulate: false,
                });
            }
        }
    }
    Ok(())
}
