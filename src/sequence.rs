//! The non-fragmented AVIF sequence subset of ISO BMFF. All positions are
//! absolute offsets into the original input. No sample data is copied here.
use crate::{Error, Options, Result, invalid};
type Atom<'a> = (&'a [u8], &'a [u8]);
fn field<const N: usize>(s: &[u8], pos: usize) -> Result<[u8; N]> {
    s.get(pos..)
        .and_then(|b| b.first_chunk())
        .copied()
        .ok_or_else(|| invalid("short movie field"))
}
fn u32at(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(field(b, i)?))
}
fn u64at(b: &[u8], i: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(field(b, i)?))
}
fn skip(s: &[u8], n: usize) -> Result<&[u8]> {
    s.get(n..).ok_or_else(|| invalid("short ISO box"))
}
fn atoms(mut s: &[u8]) -> Result<Vec<Atom<'_>>> {
    let mut out = Vec::new();
    while !s.is_empty() {
        if out.len() >= 16384 {
            return Err(Error::Limit("ISO box count"));
        }
        let (header, n) = match u32at(s, 0)? {
            0 => (8, s.len()),
            1 => (16, usize::try_from(u64at(s, 8)?).map_err(invalid)?),
            n => (8, n as usize),
        };
        let body = s
            .get(header..n)
            .ok_or_else(|| invalid("invalid box size"))?;
        out.push((&s[4..8], body));
        s = &s[n..];
    }
    Ok(out)
}
fn find<'a>(s: &'a [u8], key: &[u8]) -> Result<Option<&'a [u8]>> {
    Ok(atoms(s)?.into_iter().find(|v| v.0 == key).map(|v| v.1))
}
fn child<'a>(s: &'a [u8], key: &[u8]) -> Result<&'a [u8]> {
    find(s, key)?.ok_or_else(|| invalid(format!("missing {} box", String::from_utf8_lossy(key))))
}
fn duration(b: &[u8], i: usize) -> Result<u64> {
    match b.first() {
        Some(1) => u64at(b, i + 8),
        Some(0) => Ok(u64::from(u32at(b, i)?)),
        _ => Err(invalid("unknown duration version")),
    }
}
fn plays(track: &[u8]) -> Result<u32> {
    let Some(edts) = find(track, b"edts")? else {
        return Ok(1);
    };
    let ed = child(edts, b"elst")?;
    if u32at(ed, 0)? & 1 == 0 {
        return Ok(1);
    }
    if u32at(ed, 4)? != 1 {
        return Err(invalid("unsupported AVIF edit list"));
    }
    let step = match ed[0] {
        1 => u64at(ed, 8)?,
        0 => u64::from(u32at(ed, 8)?),
        _ => return Err(invalid("unsupported edit version")),
    };
    let header = child(track, b"tkhd")?;
    let total = duration(header, 20)?;
    if step == 0 {
        return Err(invalid("zero movie duration"));
    }
    if total == u64::MAX || (header[0] == 0 && total == u32::MAX as u64) {
        return Ok(0);
    }
    Ok(u32::try_from(total.div_ceil(step).max(1)).unwrap_or(u32::MAX))
}
pub(crate) struct Track<'a> {
    pub samples: Vec<&'a [u8]>,
    pub durations: Vec<u32>,
    pub scale: u32,
    pub count: usize,
}
pub(crate) struct Movie<'a> {
    pub color: Track<'a>,
    pub alpha: Option<Track<'a>>,
    pub plays: u32,
    pub premul: bool,
}
fn table(t: &[u8], stride: usize) -> Result<&[u8]> {
    let n = u32at(t, 4)? as usize;
    let rows = skip(t, 8)?;
    if n > 100_000 || rows.len() != n * stride {
        return Err(invalid("bad sample table"));
    }
    Ok(rows)
}
fn track<'a>(bytes: &'a [u8], mdia: &[u8], opts: Options) -> Result<Track<'a>> {
    let mdhd = child(mdia, b"mdhd")?;
    let scale = u32at(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?;
    if scale == 0 {
        return Err(invalid("zero media timescale"));
    }
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let desc = child(stbl, b"stsd")?;
    let entry = child(skip(desc, 8)?, b"av01")?;
    let width = u16::from_be_bytes(field(entry, 24)?) as u32;
    let height = u16::from_be_bytes(field(entry, 26)?) as u32;
    let sizes = child(stbl, b"stsz")?;
    let fixed = u32at(sizes, 4)? as usize;
    let count = u32at(sizes, 8)? as usize;
    if count == 0 || count > 100_000 {
        return Err(invalid("invalid AVIF sequence length"));
    }
    let take = if opts.first_only { 1 } else { count };
    opts.limits.check(width, height, take)?;
    let mut durations = Vec::with_capacity(take);
    let mut sum = 0usize;
    for row in table(child(stbl, b"stts")?, 8)?.as_chunks::<8>().0 {
        let len = u32at(row, 0)? as usize;
        if len > count - sum {
            return Err(invalid("invalid samples per duration"));
        }
        sum += len;
        durations.resize(sum.min(take), u32at(row, 4)?)
    }
    if sum != count {
        return Err(invalid("incomplete duration table"));
    }
    if let Some(ctts) = find(stbl, b"ctts")?
        && table(ctts, 8)?
            .as_chunks::<8>()
            .0
            .iter()
            .any(|row| row[4..] != [0; 4])
    {
        return Err(invalid("reordered AVIF presentation times unsupported"));
    }
    let rules = table(child(stbl, b"stsc")?, 12)?;
    if u32at(rules, 0)? != 1 {
        return Err(invalid("missing first chunk"));
    }
    let (offsets, stride) = if let Some(o) = find(stbl, b"stco")? {
        (table(o, 4)?, 4)
    } else {
        (table(child(stbl, b"co64")?, 8)?, 8)
    };
    let mut samples = Vec::with_capacity(take);
    let mut rule = 0;
    for (i, row) in offsets.chunks_exact(stride).enumerate() {
        while rule + 12 < rules.len() && u32at(rules, rule + 12)? as usize <= i + 1 {
            rule += 12
        }
        let per_chunk = u32at(rules, rule + 4)? as usize;
        if per_chunk == 0 || per_chunk > count - samples.len() || u32at(rules, rule + 8)? != 1 {
            return Err(invalid("unsupported sample description"));
        }
        let mut pos = if stride == 4 {
            u32at(row, 0)? as usize
        } else {
            usize::try_from(u64at(row, 0)?).map_err(invalid)?
        };
        for _ in 0..per_chunk {
            let n = if fixed > 0 {
                fixed
            } else {
                u32at(sizes, 12 + samples.len() * 4)? as usize
            };
            let end = pos
                .checked_add(n)
                .ok_or_else(|| invalid("sample position overflow"))?;
            let data = bytes
                .get(pos..end)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| invalid("invalid sample range"))?;
            samples.push(data);
            pos = end;
            if samples.len() == take {
                return Ok(Track {
                    samples,
                    durations,
                    scale,
                    count,
                });
            }
        }
    }
    Err(invalid("incomplete AVIF sample table"))
}
pub(crate) fn movie(bytes: &[u8], o: Options) -> Result<Movie<'_>> {
    let moov = child(bytes, b"moov")?;
    let mut primary = None;
    let mut aux = None;
    let mut loops = 1;
    let mut premul = false;
    for (name, tr) in atoms(moov)? {
        if name != b"trak" {
            continue;
        }
        let mdia = child(tr, b"mdia")?;
        let handler = field::<4>(child(mdia, b"hdlr")?, 8)?;
        if !matches!(&handler, b"pict" | b"vide" | b"auxv") {
            continue;
        }
        let refs = find(tr, b"tref")?.unwrap_or_default();
        if &handler == b"auxv" || find(refs, b"auxl")?.is_some() {
            if aux.is_some() {
                return Err(invalid("multiple auxiliary tracks"));
            }
            aux = Some(track(bytes, mdia, o)?)
        } else if primary.is_none() {
            loops = plays(tr)?;
            premul = find(refs, b"prem")?.is_some();
            primary = Some(track(bytes, mdia, o)?)
        }
    }
    let color = primary.ok_or_else(|| invalid("missing AVIF image track"))?;
    if let Some(a) = &aux
        && (a.count != color.count
            || a.durations.iter().zip(&color.durations).any(|(&x, &y)| {
                u64::from(x) * u64::from(color.scale) != u64::from(y) * u64::from(a.scale)
            }))
    {
        return Err(invalid("alpha track timing differs"));
    }
    Ok(Movie {
        color,
        alpha: aux,
        plays: loops,
        premul,
    })
}

// Standard AVIF encoders often attach the primary ICC profile to item properties.
pub(crate) fn profile(bytes: &[u8]) -> Option<&[u8]> {
    let meta = skip(child(bytes, b"meta").ok()?, 4).ok()?;
    let props = child(child(meta, b"iprp").ok()?, b"ipco").ok()?;
    atoms(props)
        .ok()?
        .into_iter()
        .filter(|(k, _)| *k == b"colr")
        .find_map(|(_, p)| p.strip_prefix(b"prof").or_else(|| p.strip_prefix(b"rICC")))
}
