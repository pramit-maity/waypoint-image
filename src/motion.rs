//! Travel in distance order along a bounded SVG path.
use crate::{Error, Result, invalid};
use kurbo::{BezPath, ParamCurve, ParamCurveArclen, PathSeg};
use resvg::usvg::roxmltree::Node;

pub(super) struct Motion {
    path: Vec<(PathSeg, f64)>,
    length: f64,
    tangent: bool,
    angle: f64,
}
impl Motion {
    pub fn parse(node: Node<'_, '_>) -> Result<Self> {
        let d = if let Some(p) = node
            .children()
            .find(|p| p.is_element() && p.tag_name().name() == "mpath")
        {
            let id = p
                .attributes()
                .find(|a| a.name() == "href")
                .and_then(|a| a.value().strip_prefix('#'))
                .ok_or_else(|| invalid("expected local motion path"))?;
            node.document()
                .descendants()
                .find(|v| {
                    v.is_element() && v.tag_name().name() == "path" && v.attribute("id") == Some(id)
                })
                .and_then(|v| v.attribute("d"))
        } else {
            node.attribute("path")
        }
        .ok_or_else(|| invalid("missing motion path"))?;
        let (tangent, angle) = match node.attribute("rotate").unwrap_or("0").trim() {
            "auto" => (true, 0.),
            "auto-reverse" => (true, 180.),
            n => (false, crate::smil::number(n)?),
        };
        Self::from_path(d, tangent, angle)
    }
    pub fn length(&self) -> f64 {
        self.length
    }
    pub fn from_path(d: &str, tangent: bool, angle: f64) -> Result<Self> {
        if d.len() > 65536 {
            return Err(Error::Limit("motion path length"));
        }
        let bez = BezPath::from_svg(d).map_err(invalid)?;
        if !bez.is_finite() || bez.elements().len() > 4096 {
            return Err(invalid("invalid or excessive motion path"));
        }
        let mut path = Vec::new();
        let mut length = 0.;
        for s in bez.segments() {
            let len = s.arclen(0.01);
            if !len.is_finite() || len > 1e8 {
                return Err(invalid("motion segment length"));
            }
            if len > 0. {
                length += len;
                path.push((s, length));
            }
        }
        if path.is_empty() {
            return Err(invalid("motion path has no length"));
        }
        Ok(Self {
            path,
            length,
            tangent,
            angle,
        })
    }
    pub fn transform(&self, fraction: f64) -> String {
        let distance = self.length * fraction.clamp(0., 1.);
        let i = self
            .path
            .partition_point(|(_, end)| *end < distance)
            .min(self.path.len() - 1);
        let s = self.path[i].0;
        let start = if i == 0 { 0. } else { self.path[i - 1].1 };
        let t = s.inv_arclen(distance - start, 0.001);
        let p = s.eval(t);
        let mut angle = self.angle;
        if self.tangent {
            let d = s.eval((t + 1e-5).min(1.)) - s.eval((t - 1e-5).max(0.));
            angle += d.y.atan2(d.x).to_degrees();
        }
        format!("translate({} {}) rotate({angle})", p.x, p.y)
    }
}

/// Invert the time axis of a monotone cubic timing function.
pub(super) fn ease([x1, y1, x2, y2]: [f64; 4], progress: f64) -> f64 {
    if progress <= 0. || progress >= 1. {
        return progress;
    }
    let bez = |a: f64, b: f64, t: f64| 3. * t * (1. - t) * ((1. - t) * a + t * b) + t * t * t;
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..30 {
        let t = (lo + hi) * 0.5;
        if bez(x1, x2, t) < progress {
            lo = t;
        } else {
            hi = t;
        }
    }
    bez(y1, y2, (lo + hi) * 0.5)
}
