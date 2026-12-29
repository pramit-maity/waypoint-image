//! One clock for CSS animations and declarative SVG.
use super::{Result, invalid, number};
#[derive(Clone, Debug, Default)]
pub(super) enum Easing {
    #[default]
    Linear,
    Curve([f64; 4]),
    Steps(u32, bool, i32),
    Stops(Vec<(f64, f64)>),
    Hold,
}
impl Easing {
    pub fn parse(s: &str) -> Option<Self> {
        let params = |name: &str| s.strip_prefix(name)?.strip_suffix(')');
        let curve = match s.trim() {
            "linear" => return Some(Self::Linear),
            "ease" => [0.25, 0.1, 0.25, 1.],
            "ease-in" => [0.42, 0., 1., 1.],
            "ease-out" => [0., 0., 0.58, 1.],
            "ease-in-out" => [0.42, 0., 0.58, 1.],
            "step-start" => return Some(Self::Steps(1, true, 0)),
            "step-end" => return Some(Self::Steps(1, false, 0)),
            _ if s.starts_with("steps(") => {
                let mut v = params("steps(")?.split(',').map(str::trim);
                let n = v.next()?.parse::<u32>().ok()?;
                let (start, extra) = match v.next().unwrap_or("end") {
                    "end" | "jump-end" => (false, 0),
                    "start" | "jump-start" => (true, 0),
                    "jump-both" => (true, 1),
                    "jump-none" if n > 1 => (false, -1),
                    _ => return None,
                };
                return (n > 0 && n <= 1_000_000 && v.next().is_none())
                    .then_some(Self::Steps(n, start, extra));
            }
            _ if s.starts_with("linear(") => {
                let mut points = Vec::new();
                for p in params("linear(")?.split(',') {
                    let mut v = p.split_whitespace();
                    let y = number(v.next()?).ok()?;
                    let mut count = 0;
                    for offset in v {
                        count += 1;
                        if count > 2 {
                            return None;
                        }
                        points.push((number(offset.strip_suffix('%')?).ok()? / 100., y));
                    }
                    if count == 0 {
                        points.push((f64::NAN, y));
                    }
                    if points.len() > 128 {
                        return None;
                    }
                }
                let last = points.len().checked_sub(1)?;
                if last == 0 {
                    return None;
                }
                if points[0].0.is_nan() {
                    points[0].0 = 0.
                }
                if points[last].0.is_nan() {
                    points[last].0 = 1.
                }
                let mut a = 0;
                for b in 1..=last {
                    if points[b].0.is_nan() {
                        continue;
                    }
                    points[b].0 = points[b].0.max(points[a].0);
                    for i in a + 1..b {
                        points[i].0 = points[a].0
                            + (points[b].0 - points[a].0) * (i - a) as f64 / (b - a) as f64;
                    }
                    a = b;
                }
                return Some(Self::Stops(points));
            }
            _ => params("cubic-bezier(")?
                .split(',')
                .map(number)
                .collect::<Result<Vec<_>>>()
                .ok()?
                .try_into()
                .ok()?,
        };
        ((0.0..=1.).contains(&curve[0]) && (0.0..=1.).contains(&curve[2]))
            .then_some(Self::Curve(curve))
    }
    pub fn at(&self, t: f64) -> f64 {
        match self {
            Self::Hold => 0.,
            Self::Linear => t,
            Self::Curve(c) => crate::motion::ease(*c, t),
            Self::Steps(n, start, extra) => (((t * *n as f64).floor() + u32::from(*start) as f64)
                / (*n as f64 + *extra as f64))
                .clamp(0., 1.),
            Self::Stops(p) => {
                let i = p.partition_point(|(x, _)| *x <= t);
                if i == 0 {
                    return p[0].1;
                }
                let (x, y) = p[i - 1];
                if let Some(&(x2, y2)) = p.get(i) {
                    y + (y2 - y) * (t - x) / (x2 - x)
                } else {
                    y
                }
            }
        }
    }
}
pub(super) fn clock(s: &str) -> Result<f64> {
    let s = s.trim();
    if s.contains(':') {
        let mut v = 0.;
        for (count, x) in s.trim_start_matches(['-', '+']).split(':').enumerate() {
            let n = number(x)?;
            if (count > 0 && n >= 60.) || n < 0. || count >= 3 {
                return Err(invalid("bad SVG clock"));
            }
            v = v * 60. + n;
        }
        return Ok(v * if s.starts_with('-') { -1000. } else { 1000. });
    }
    for (suffix, f) in [
        ("ms", 1.),
        ("min", 60000.),
        ("h", 3600000.),
        ("s", 1000.),
        ("", 1000.),
    ] {
        if let Some(n) = s.strip_suffix(suffix) {
            return Ok(number(n)? * f);
        }
    }
    Err(invalid("bad SVG time"))
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Timing {
    pub start: f64,
    pub duration: f64,
    pub active: f64,
    pub backwards: bool,
    pub forwards: bool,
    pub reverse: bool,
    pub alternate: bool,
    pub paused: bool,
}
impl Timing {
    pub fn phase(self, ms: f64) -> Option<(f64, f64)> {
        let t = if self.paused { 0. } else { ms } - self.start;
        let done = t >= self.active;
        if (t < 0. && !self.backwards) || (done && !self.forwards) {
            return None;
        }
        let progress = if self.duration == 0. {
            f64::from(done)
        } else {
            t.clamp(0., self.active) / self.duration
        };
        let mut iteration = progress.floor();
        let mut phase = progress.fract();
        if done && phase == 0. && iteration > 0. {
            phase = 1.;
            iteration -= 1.;
        }
        if self.reverse ^ (self.alternate && iteration % 2. == 1.) {
            phase = 1. - phase;
        }
        Some((phase, iteration))
    }
}
fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b)
    }
    a
}
/// A repeated frame buffer must line up with *all* repeating clocks.
/// A lead-in or a finite overlay cannot be encoded with one loop count.
pub(super) fn playback(clocks: &[Timing], clip: Option<u32>) -> (u32, u32) {
    if let Some(ms) = clip {
        return (ms, 1);
    }
    let mut cycle = 1u64;
    let mut finite = 0f64;
    let mut lead = 0f64;
    let mut looping = false;
    for c in clocks {
        if c.active.is_finite() {
            finite = finite.max(c.start + c.active);
            continue;
        }
        looping = true;
        lead = lead.max(c.start);
        let ms = (c.duration * if c.alternate { 2. } else { 1. })
            .round()
            .max(1.) as u64;
        cycle = (cycle / gcd(cycle, ms))
            .saturating_mul(ms)
            .min(u32::MAX.into());
    }
    if looping {
        return (
            (lead.max(finite) + cycle as f64).ceil() as u32,
            u32::from(lead > 0. || finite > 0.),
        );
    }
    if let [c] = clocks {
        let plays = c.active / c.duration;
        if c.start == 0.
            && !c.alternate
            && plays >= 1.
            && plays.fract() == 0.
            && plays <= u32::MAX as f64
        {
            return (c.duration.round().max(1.) as u32, plays as u32);
        }
    }
    (finite.ceil().max(1.) as u32, 1)
}
