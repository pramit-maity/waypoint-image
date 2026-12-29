//! Compile SVG and CSS animations to one bounded, seekable timeline.
mod css;
mod timing;
mod values;
use crate::{Error, Options, Result, invalid};
use resvg::usvg::roxmltree::{Document, Node};
use std::{collections::BTreeMap, ops::Range};
use timing::{Easing, Timing, clock};
use values::{Value, bounds, initial, list, property};

type Sample<'a, 'i> = (Node<'a, 'i>, Value, String, Option<(f64, f64)>);
struct Track<'a, 'i> {
    node: Node<'a, 'i>,
    prop: String,
    timing: Timing,
    keys: Vec<f64>,
    values: Vec<Value>,
    easing: Vec<Easing>,
    motion: Option<crate::motion::Motion>,
    pivot: Option<(f64, f64)>,
    additive: bool,
    accumulate: bool,
}
pub(super) struct Timeline<'a, 'i> {
    tracks: Vec<Track<'a, 'i>>,
    styles: Vec<(Range<usize>, String)>,
    pub count: usize,
    pub plays: Option<u32>,
    pub ms: u32,
}
pub(super) fn number(s: &str) -> Result<f64> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && x.abs() <= 1e9)
        .ok_or_else(|| invalid("unsupported SVG animation number"))
}

fn resolve_time(spec: &str, anchors: &BTreeMap<&str, Timing>) -> Result<Option<f64>> {
    let mut first = None;
    for part in spec.split(';').map(str::trim) {
        if part == "indefinite" || part.is_empty() {
            continue;
        }
        let value = if let Ok(value) = clock(part) {
            value
        } else if let Some((id, tail)) = part
            .rsplit_once(".end")
            .or_else(|| part.rsplit_once(".begin"))
        {
            let Some(anchor) = anchors.get(id) else {
                return Ok(None);
            };
            let offset = if tail.trim().is_empty() {
                0.
            } else {
                clock(&tail.replace(' ', ""))?
            };
            anchor.start
                + if part[id.len()..].starts_with(".end") {
                    anchor.active
                } else {
                    0.
                }
                + offset
        } else if part.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            // No interactive event source in an image.
            continue;
        } else {
            return Err(invalid("invalid SVG animation time"));
        };
        first = Some(first.map_or(value, |v: f64| v.min(value)));
    }
    Ok(Some(first.unwrap_or(f64::INFINITY)))
}
fn smil_time(n: Node<'_, '_>, anchors: &BTreeMap<&str, Timing>) -> Result<Option<Timing>> {
    let Some(start) = resolve_time(n.attribute("begin").unwrap_or("0"), anchors)? else {
        return Ok(None);
    };
    let Some(end) = resolve_time(n.attribute("end").unwrap_or("indefinite"), anchors)? else {
        return Ok(None);
    };
    let set = n.has_tag_name("set");
    let duration = match n.attribute("dur") {
        None | Some("indefinite") if set => {
            if end.is_finite() {
                end - start
            } else {
                1000.
            }
        }
        Some(d) => clock(d)?,
        None => return Err(invalid("missing SVG duration")),
    };
    if duration < 0.001 {
        return Err(invalid("invalid SVG duration"));
    }
    let repeats = match n.attribute("repeatCount") {
        Some("indefinite") => f64::INFINITY,
        Some(x) => number(x)?,
        None if n.attribute("repeatDur").is_some() => f64::INFINITY,
        None => 1.,
    };
    let limit = match n.attribute("repeatDur") {
        None | Some("indefinite") => f64::INFINITY,
        Some(t) => clock(t)?,
    };
    let active = (duration * repeats).min(limit).min(end - start);
    if active <= 0. {
        return Err(invalid("invalid SVG active duration"));
    }
    Ok(Some(Timing {
        start,
        duration,
        active,
        backwards: false,
        forwards: n.attribute("fill") == Some("freeze")
            || (set
                && n.attribute("dur").is_none()
                && !end.is_finite()
                && n.attribute("repeatDur").is_none()),
        reverse: false,
        alternate: false,
        paused: false,
    }))
}
fn smil<'a, 'i>(n: Node<'a, 'i>, timing: Timing) -> Result<Track<'a, 'i>> {
    let doc = n.document();
    let node = if let Some(a) = n.attributes().find(|a| a.name() == "href") {
        let id = a
            .value()
            .strip_prefix('#')
            .ok_or_else(|| invalid("external animation target"))?;
        doc.descendants()
            .find(|v| v.is_element() && v.attribute("id") == Some(id))
    } else {
        n.parent_element()
    }
    .ok_or_else(|| invalid("missing animation target"))?;
    let path_motion = n.has_tag_name("animateMotion");
    let motion = if path_motion
        && (n.attribute("path").is_some() || n.children().any(|c| c.has_tag_name("mpath")))
    {
        Some(crate::motion::Motion::parse(n)?)
    } else {
        None
    };
    let prop = n.attribute("attributeName").unwrap_or("transform");
    if !property(prop)
        || node == doc.root_element()
        || node.has_tag_name("style")
        || path_motion && prop != "transform"
    {
        return Err(invalid("unsupported SMIL property or target"));
    }
    let b = bounds(node, false);
    let kind = if n.has_tag_name("animateTransform") || path_motion {
        let name = n.attribute("type").unwrap_or("translate");
        if !matches!(name, "translate" | "rotate" | "scale" | "skewX" | "skewY")
            || !matches!(prop, "transform" | "gradientTransform" | "patternTransform")
        {
            return Err(invalid("bad transform"));
        }
        Some(name)
    } else {
        None
    };
    let parse = |s: &str| -> Result<Value> {
        if let Some(kind) = kind {
            if !s
                .bytes()
                .all(|c| c.is_ascii_digit() || b" \n\r\t,.-+eE".contains(&c))
            {
                return Err(invalid("invalid transform arguments"));
            }
            Value::transform(&format!("{kind}({s})"), b)
        } else {
            Value::parse(prop, s, b)
        }
    };
    let mut values = if motion.is_some() {
        let mut points = Vec::new();
        for v in n
            .attribute("keyPoints")
            .unwrap_or("0;1")
            .trim_end_matches(';')
            .split(';')
            .take(1025)
        {
            if !(0.0..=1.).contains(&number(v)?) {
                return Err(invalid("motion key point"));
            }
            points.push(Value::parse("x", v, b)?);
        }
        points
    } else if n.has_tag_name("set") {
        vec![
            parse(
                n.attribute("to")
                    .ok_or_else(|| invalid("missing set value"))?
            )?;
            2
        ]
    } else if let Some(all) = n.attribute("values") {
        all.trim()
            .trim_end_matches(';')
            .split(';')
            .take(1025)
            .map(parse)
            .collect::<Result<Vec<_>>>()?
    } else {
        let from = if let Some(v) = n.attribute("from") {
            parse(v)?
        } else if kind.is_some() {
            Value::transform("none", b)?
        } else {
            parse(node.attribute(prop).unwrap_or_else(|| initial(prop)))?
        };
        let by = n.attribute("to").is_none();
        let to = parse(
            n.attribute("to")
                .or_else(|| n.attribute("by"))
                .ok_or_else(|| invalid("missing animation endpoint"))?,
        )?;
        let mut v = vec![from, to];
        Value::normalize(&mut v);
        if by {
            let (start, end) = v.split_at_mut(1);
            end[0].add(&start[0], 1.)?
        }
        v
    };
    if !(2..=1024).contains(&values.len()) {
        return Err(invalid("invalid SVG keyframe count"));
    }
    Value::normalize(&mut values);
    let count = values.len();
    let mode = n.attribute("calcMode").unwrap_or("linear");
    let discrete = mode == "discrete";
    let mut keys = if let Some(times) = n.attribute("keyTimes").filter(|_| mode != "paced") {
        times
            .trim()
            .trim_end_matches(';')
            .split(';')
            .take(1025)
            .map(number)
            .collect::<Result<Vec<_>>>()?
    } else {
        (0..count)
            .map(|i| i as f64 / (count - usize::from(!discrete)) as f64)
            .collect()
    };
    if mode == "paced" {
        let mut lengths = vec![0.];
        let mut length = 0.;
        for p in values.windows(2) {
            length += p[0].distance(&p[1]);
            lengths.push(length)
        }
        if length > 0. {
            keys = lengths.into_iter().map(|d| d / length).collect()
        }
    }
    if keys.len() != count
        || keys[0] != 0.
        || (!discrete && keys[count - 1] != 1.)
        || keys[count - 1] > 1.
        || keys.windows(2).any(|v| v[0] > v[1])
    {
        return Err(invalid("invalid SMIL key times"));
    }
    let easing = if mode == "spline" {
        let mut curves = Vec::new();
        for item in n
            .attribute("keySplines")
            .ok_or_else(|| invalid("missing keySplines"))?
            .trim()
            .trim_end_matches(';')
            .split(';')
            .take(1025)
        {
            let v = list(item).take(5).map(number).collect::<Result<Vec<_>>>()?;
            if v.iter().any(|x| !(0.0..=1.).contains(x)) {
                return Err(invalid("spline control point"));
            }
            curves.push(Easing::Curve(
                v.try_into().map_err(|_| invalid("spline parameters"))?,
            ));
        }
        if curves.len() + 1 != count {
            return Err(invalid("wrong number of splines"));
        }
        curves
    } else {
        vec![if discrete {
            Easing::Hold
        } else {
            Easing::Linear
        }]
    };
    Ok(Track {
        node,
        prop: prop.to_owned(),
        values,
        keys,
        timing,
        easing,
        motion,
        pivot: None,
        additive: n.attribute("additive") == Some("sum")
            || path_motion && n.attribute("additive") != Some("replace"),
        accumulate: n.attribute("accumulate") == Some("sum"),
    })
}

impl<'a, 'i> Timeline<'a, 'i> {
    pub(super) fn parse(doc: &'a Document<'i>, o: Options) -> Result<Self> {
        if !(1..=120).contains(&o.svg_fps) || o.svg_duration_ms == Some(0) {
            return Err(invalid("SVG playback options"));
        }
        let mut tracks = Vec::new();
        let mut styles = Vec::new();
        css::compile(doc, o.reduced_motion, &mut styles, &mut tracks)?;
        let nodes: Vec<_> = doc
            .descendants()
            .filter(|n| {
                n.is_element()
                    && matches!(
                        n.tag_name().name(),
                        "animate" | "animateTransform" | "animateColor" | "animateMotion" | "set"
                    )
            })
            .take(257)
            .collect();
        if nodes.len() + tracks.len() > 256 {
            return Err(Error::Limit("SVG animation tracks"));
        }
        if nodes.iter().any(|n| {
            n.attributes().any(|a| {
                a.value().len()
                    > if matches!(
                        a.name(),
                        "begin" | "end" | "dur" | "repeatCount" | "repeatDur"
                    ) {
                        4096
                    } else {
                        1 << 20
                    }
            })
        }) {
            return Err(Error::Limit("SVG animation attribute length"));
        }
        // Resolve forward and backward syncbase references without recursive traversal.
        let mut times = vec![None; nodes.len()];
        let mut anchors = BTreeMap::new();
        for _ in 0..nodes.len() {
            let mut changed = false;
            for (&n, slot) in nodes.iter().zip(&mut times) {
                if slot.is_none()
                    && let Some(t) = smil_time(n, &anchors)?
                {
                    *slot = Some(t);
                    if let Some(id) = n.attribute("id") {
                        anchors.insert(id, t);
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut smil_size = 0;
        for (n, time) in nodes.into_iter().zip(times) {
            if let Some(time) = time
                && time.start.is_finite()
            {
                let track = smil(n, time)?;
                smil_size += track.values.iter().map(|v| v.data.len() + 1).sum::<usize>();
                if smil_size > 262144 {
                    return Err(Error::Limit("SVG animation coordinates"));
                }
                tracks.push(track)
            }
        }
        let costs = tracks
            .iter()
            .flat_map(|t| &t.values)
            .map(|v| v.data.len() + 1)
            .sum::<usize>();
        if costs > 262144 {
            return Err(Error::Limit("SVG animation coordinates"));
        }
        let clocks: Vec<_> = tracks
            .iter()
            .map(|t| t.timing)
            .filter(|t| !t.paused && t.duration > 0.)
            .collect();
        let (ms, plays) = timing::playback(&clocks, o.svg_duration_ms);
        let animate =
            !clocks.is_empty() && !o.first_only && !o.reduced_motion && o.svg_time_ms.is_none();
        let count = if animate {
            (u64::from(ms) * u64::from(o.svg_fps)).div_ceil(1000).max(1)
        } else {
            1
        };
        if count > o.limits.max_frames as u64 || count > u64::from(u32::MAX / 1000) {
            return Err(Error::Limit(
                "SVG frames, try --svg-time-ms or --svg-duration-ms",
            ));
        }
        Ok(Self {
            tracks,
            styles,
            ms,
            count: count as usize,
            plays: animate.then_some(plays),
        })
    }

    pub(super) fn snapshot(&self, original: &str, time: f64) -> Result<String> {
        // Coalesce all changes to one property. Never insert an unparsed animation value.
        let mut result: BTreeMap<(usize, &str), Sample<'a, 'i>> = BTreeMap::new();
        for t in &self.tracks {
            let Some((pos, iteration)) = t.timing.phase(time) else {
                continue;
            };
            let i = t.keys.partition_point(|&x| x <= pos).saturating_sub(1);
            let j = (i + 1).min(t.keys.len() - 1);
            let phase = if i == j {
                0.
            } else {
                let fraction = (pos - t.keys[i]) / (t.keys[j] - t.keys[i]);
                t.easing.get(i).unwrap_or(&t.easing[0]).at(fraction)
            };
            let mut value = t.values[i].mix(&t.values[j], phase);
            if t.accumulate && iteration > 0. {
                value.add(t.values.last().unwrap(), iteration)?
            }
            let key = (t.node.range().start, t.prop.as_str());
            let mut text = if let Some(m) = &t.motion {
                m.transform(value.data[0])
            } else {
                value.render()
            };
            if t.additive {
                let previous = result.get(&key);
                let base = t
                    .node
                    .attribute(t.prop.as_str())
                    .unwrap_or_else(|| initial(&t.prop));
                if matches!(
                    t.prop.as_str(),
                    "transform" | "gradientTransform" | "patternTransform"
                ) {
                    let old = match previous {
                        Some((_, _, s, _)) => s.clone(),
                        None => Value::transform(base, bounds(t.node, false))?.render(),
                    };
                    text = format!("{old} {text}");
                } else {
                    let old = match previous {
                        Some((_, v, _, _)) => v.clone(),
                        None => Value::parse(&t.prop, base, bounds(t.node, false))?,
                    };
                    value.add(&old, 1.)?;
                    text = value.render();
                }
            }
            result.insert(key, (t.node, value, text, t.pivot));
        }
        // CSS individual transforms compose in a defined order, regardless of
        // declaration order. Motion follows them and precedes the transform list.
        let targets: std::collections::BTreeSet<_> = result
            .keys()
            .filter(|(_, k)| k.starts_with("css-") || *k == "offset-distance")
            .map(|(id, _)| *id)
            .collect();
        for id in targets {
            let mut combined = None;
            let mut pieces = Vec::new();
            for k in [
                "css-translate",
                "css-rotate",
                "css-scale",
                "offset-distance",
                "transform",
            ] {
                if let Some((node, val, mut s, pivot)) = result.remove(&(id, k)) {
                    if let Some((x, y)) = pivot {
                        if k == "offset-distance" {
                            s = format!("{s} translate({} {})", -x, -y)
                        } else {
                            s = format!("translate({x} {y}) {s} translate({} {})", -x, -y)
                        }
                    }
                    pieces.push(s);
                    combined = Some((node, val, k));
                }
            }
            if let Some((node, val, k)) = combined {
                if k != "transform"
                    && let Some(base) = node.attribute("transform")
                {
                    pieces.push(Value::transform(base, bounds(node, false))?.render());
                }
                result.insert(
                    (id, "transform"),
                    (node, val, pieces.join(" "), Some((0., 0.))),
                );
            }
        }
        let mut edits = self.styles.clone();
        let mut inline = BTreeMap::<usize, String>::new();
        for ((_, prop), (node, _, mut text, pivot)) in result {
            let start = node.range().start;
            let insert = original[node.range()]
                .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                .ok_or_else(|| invalid("bad animation target"))?
                + start;
            if matches!(
                prop,
                "transform"
                    | "opacity"
                    | "fill"
                    | "stroke"
                    | "color"
                    | "font-size"
                    | "letter-spacing"
                    | "word-spacing"
                    | "visibility"
                    | "display"
            ) || prop.starts_with("stroke-")
                || prop.starts_with("fill-")
                || prop.starts_with("stop-")
                || prop.starts_with("flood-")
            {
                let existing = node.attribute_node("style").map(|a| a.range_value().end);
                let style = inline.entry(existing.unwrap_or(insert)).or_insert_with(|| {
                    if existing.is_none() {
                        " style=\"".into()
                    } else {
                        String::new()
                    }
                });
                if !style.ends_with('"')
                    && (!style.is_empty()
                        || node
                            .attribute("style")
                            .is_some_and(|s| !s.trim().is_empty()))
                {
                    style.push(';');
                }
                if let Some((x, y)) = pivot {
                    text = format!("translate({x} {y}) {text} translate({} {})", -x, -y);
                    style.push_str("transform-origin:0 0;");
                }
                style.push_str(&format!("{prop}:{text}"));
            } else if let Some(a) = node.attribute_node(prop) {
                edits.push((a.range_value(), text));
            } else {
                edits.push((insert..insert, format!(" {prop}=\"{text}\"")));
            }
        }
        for (at, mut text) in inline {
            if text.starts_with(" style=") {
                text.push('"')
            }
            edits.push((at..at, text));
        }
        edits.sort_by_key(|(range, _)| range.start);
        let mut s = String::with_capacity(original.len());
        let mut last = 0;
        for (range, value) in edits {
            if last > range.start {
                return Err(invalid("overlapping SVG animation targets"));
            }
            s.push_str(&original[last..range.start]);
            s.push_str(&value);
            last = range.end;
            if s.len() > 16 << 20 {
                return Err(Error::Limit("SVG snapshot size"));
            }
        }
        s.push_str(&original[last..]);
        Ok(s)
    }
}
