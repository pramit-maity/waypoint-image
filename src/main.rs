#![forbid(unsafe_code)]
use browser_image::{Frame, Options, decode_isolated};
use std::{
    env,
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::Path,
    process::ExitCode,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const HELP: &str = r#"imgdecode 0.6.0    Browser component 5

  imgdecode --self-test
  imgdecode --demo --png sample.png
  imgdecode picture.jpg --png view.png --json info.json
  imgdecode animation.webp --frames new_folder --frame 2 --png third.png
  imgdecode - --first --rgba first.rgba

Input       File path, - for stdin, or --demo
Outputs     --png PATH       Export a PNG of the selected frame
            --rgba PATH      Export raw top-down RGBA8
            --json PATH      Write metadata or use - for stdout
            --apng PATH      Export full-color animated PNG with playback timing
            --frames DIR     Export every frame to a new directory
Options     --frame N        Zero-based index for --png and --rgba (default 0)
            --first          Decode only the first frame
            --all-avif-crops Apply even off-center AVIF clean apertures
            --no-orient      Ignore EXIF and container orientation
            --tone-map MODE  auto (default), clip, or off for raw HDR inspection
            --sdr-white N    HDR reference white in nits (80 to 500, default 203)
            --svg-time-ms N  Snapshot of a supported SVG animation
            --svg-fps N      SVG sample rate from 1 to 120 (default 25)
            --svg-duration-ms N  Export one clip of this duration
            --reduced-motion Use reduced-motion styles and freeze SVG playback
            --svg-width N    Raster width for SVG inputs
            --max-pixels N   Lower the pixel limit per frame
            --timeout-ms N   Decoder deadline in milliseconds (default 20000)
            --max-frames N   Lower the animation frame limit
            --max-mib N      Lower the total RGBA budget in MiB

Output paths must be new. With no output options, prints metadata.
"#;
fn new_file(path: &Path) -> Result<File> {
    Ok(File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?)
}
fn write_png(path: &Path, frame: &Frame) -> Result<()> {
    let mut w = BufWriter::new(new_file(path)?);
    frame.write_png(&mut w)?;
    w.flush()?;
    Ok(())
}
fn limit(value: &str, max: u64) -> Result<u64> {
    let n = value.parse::<u64>()?;
    if n == 0 || n > max {
        return Err(format!("expected 1 through {max}").into());
    }
    Ok(n)
}
fn run() -> Result<()> {
    let mode = env::args().nth(1);
    if matches!(
        mode.as_deref(),
        Some("--internal-worker-v4" | "--internal-preview-v4")
    ) {
        browser_image::worker::worker_main(mode.as_deref() == Some("--internal-preview-v4"))?;
        return Ok(());
    }
    let mut timeout = 20_000u64;
    let mut options = Options::default();
    let mut apng = None;
    let mut idx = 0usize;
    let (mut input, mut png, mut raw, mut json, mut dir) = (None, None, None, None, None);
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--self-test"] {
        return self_test();
    }
    if args.is_empty() {
        print!("{HELP}");
        return Ok(());
    }
    let mut it = args.iter().map(String::as_str);
    while let Some(k) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("missing value for {k}"));
        match k {
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(());
            }
            "--timeout-ms" => timeout = limit(value()?, 120_000)?,
            "--tone-map" => {
                options.tone_map = match value()? {
                    "auto" => browser_image::ToneMap::Auto,
                    "clip" => browser_image::ToneMap::Clip,
                    "off" => browser_image::ToneMap::Off,
                    _ => return Err("expected auto, clip or off".into()),
                }
            }
            "--sdr-white" => {
                let n = limit(value()?, 500)?;
                if n < 80 {
                    return Err("reference white must be 80 to 500".into());
                }
                options.sdr_white_nits = n as u16;
            }
            "--first" => options.first_only = true,
            "--all-avif-crops" => options.all_avif_crops = true,
            "--no-orient" => options.apply_orientation = false,
            "--svg-time-ms" => options.svg_time_ms = Some(value()?.parse()?),
            "--svg-fps" => options.svg_fps = limit(value()?, 120)? as u32,
            "--svg-duration-ms" => {
                options.svg_duration_ms = Some(limit(value()?, u32::MAX.into())? as u32)
            }
            "--reduced-motion" => options.reduced_motion = true,
            "--svg-width" => {
                options.svg_width = Some(limit(value()?, options.limits.max_side.into())? as u32)
            }
            "--max-frames" => {
                options.limits.max_frames =
                    limit(value()?, options.limits.max_frames as u64)? as usize
            }
            "--max-pixels" => {
                options.limits.max_pixels = limit(value()?, options.limits.max_pixels)?
            }
            "--max-mib" => {
                options.limits.max_output = limit(value()?, options.limits.max_output >> 20)? << 20
            }
            "--frame" => idx = value()?.parse()?,
            "--apng" => apng = Some(value()?),
            "--png" => png = Some(value()?),
            "--rgba" => raw = Some(value()?),
            "--json" => json = Some(value()?),
            "--frames" => dir = Some(value()?),
            _ if k == "-" || k == "--demo" || !k.starts_with('-') => {
                if input.replace(k).is_some() {
                    return Err("supply exactly one input".into());
                }
            }
            _ => return Err(format!("unknown option {k}").into()),
        }
    }
    if options.first_only && (idx != 0 || dir.is_some()) {
        return Err("--first cannot be combined with --frames or a nonzero frame index".into());
    }
    let source: Box<dyn Read> = match input.ok_or("supply a file, - or --demo")? {
        "--demo" => Box::new(&include_bytes!("../examples/lake.svg")[..]),
        "-" => Box::new(io::stdin().lock()),
        p => Box::new(File::open(p).map_err(|e| format!("{p}: {e}"))?),
    };
    let mut encoded = Vec::new();
    source
        .take(options.limits.max_input + 1)
        .read_to_end(&mut encoded)?;
    let data = decode_isolated(
        &env::current_exe()?,
        &encoded,
        options,
        std::time::Duration::from_millis(timeout),
    )?;
    let frame = data.frames.get(idx).ok_or_else(|| {
        format!(
            "frame {idx} out of range, decoded {} frame(s)",
            data.frames.len()
        )
    })?;
    let mut outputs = std::collections::HashSet::new();
    for p in [png, apng, raw, json.filter(|p| *p != "-"), dir]
        .into_iter()
        .flatten()
    {
        if !outputs.insert(Path::new(p)) || Path::new(p).try_exists()? {
            return Err(format!("choose a new, distinct output path for {p}").into());
        }
    }
    if let Some(p) = apng {
        if data.plays.is_none() {
            return Err("--apng requires animated input without a snapshot option".into());
        }
        let mut out = BufWriter::new(new_file(Path::new(p))?);
        data.write_apng(&mut out)?;
        out.flush()?;
    }
    if let Some(p) = png {
        write_png(Path::new(p), frame)?
    }
    if let Some(p) = raw {
        new_file(Path::new(p))?.write_all(frame.rgba())?
    }
    if let Some(p) = dir {
        fs::create_dir(p)?;
        for (i, f) in data.frames.iter().enumerate() {
            write_png(&Path::new(p).join(format!("frame-{i:04}.png")), f)?
        }
    }
    let mut metadata = serde_json::to_vec_pretty(&data.info())?;
    metadata.push(b'\n');
    if json == Some("-") || [png, apng, raw, json, dir].iter().all(Option::is_none) {
        io::stdout().lock().write_all(&metadata)?
    } else if let Some(p) = json {
        new_file(Path::new(p))?.write_all(&metadata)?
    }
    eprintln!(
        "{:?}  {} x {}  {} frame(s)  RGBA8",
        data.format,
        data.width,
        data.height,
        data.frames.len()
    );
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("imgdecode: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Verify the installed platform's worker using only built-in test data.
fn self_test() -> Result<()> {
    use browser_image::{ColorStatus, Format, Isolation};
    let exe = env::current_exe()?;
    let run =
        |bytes: &[u8], opts| decode_isolated(&exe, bytes, opts, std::time::Duration::from_secs(20));
    let opts = Options::default();
    let samples = [
        (
            Format::Avif,
            &include_bytes!("../tests/data/anim-alpha.avif")[..],
            &include_bytes!("../tests/data/anim-alpha.avif.ref")[..],
            3,
        ),
        (
            Format::Jxl,
            &include_bytes!("../tests/data/move.jxl")[..],
            &include_bytes!("../tests/data/move.jxl.ref")[..],
            0,
        ),
        (
            Format::WebP,
            &include_bytes!("../tests/data/move.webp")[..],
            &include_bytes!("../tests/data/move.webp.ref")[..],
            2,
        ),
    ];
    for (kind, bytes, reference, plays) in samples {
        let d = run(bytes, opts)?;
        if d.format != kind
            || d.plays != Some(plays)
            || d.info().frame_delays_ms != [[30, 1], [90, 1], [130, 1], [180, 1]]
            || !d.frames.iter().flat_map(|f| f.rgba()).eq(reference)
        {
            return Err(format!("{kind:?} animation verification failed").into());
        }
        if d.isolation == Isolation::InProcess {
            return Err("missing worker".into());
        }
        println!(
            "PASS  {kind:?} animation, timing and pixels  {:?}",
            d.isolation
        );
    }
    let p = run(include_bytes!("../tests/data/a98.png"), opts)?;
    if p.color_management != ColorStatus::IccToSrgb
        || p.frames[0].rgba().len() != 3072
        || !p.frames[0]
            .rgba()
            .iter()
            .zip(include_bytes!("../tests/data/a98.png.ref"))
            .all(|(a, b)| a.abs_diff(*b) <= 1)
    {
        return Err("ICC verification failed".into());
    }
    println!("PASS  embedded ICC to sRGB");
    let svg = run(
        include_bytes!("../examples/orbit.svg"),
        Options {
            svg_time_ms: Some(500),
            ..opts
        },
    )?;
    if svg.frames[0]
        .pixels
        .get_pixel_checked(160, 160)
        .map(|p| p.0)
        != Some([180, 202, 249, 255])
    {
        return Err("SVG snapshot verification failed".into());
    }
    let css = run(
        include_bytes!("../tests/svg/css-alternate.svg"),
        Options {
            svg_time_ms: Some(500),
            ..opts
        },
    )?;
    let morph = run(
        include_bytes!("../tests/svg/smil-path.svg"),
        Options {
            svg_time_ms: Some(500),
            ..opts
        },
    )?;
    if css.frames[0].pixels.get_pixel_checked(75, 15).map(|p| p.0) != Some([48, 112, 255, 255])
        || morph.frames[0]
            .pixels
            .get_pixel_checked(20, 20)
            .map(|p| p[3])
            != Some(0)
        || morph.frames[0]
            .pixels
            .get_pixel_checked(110, 20)
            .map(|p| p[3])
            != Some(255)
    {
        return Err("SVG keyframes or path morph verification failed".into());
    }
    println!("PASS  SVG orbit, CSS keyframes and path morph at 500 ms");
    if run(b"not an image", opts).is_ok() {
        return Err("malformed file accepted".into());
    }
    let jpg = run(include_bytes!("../tests/data/rotated.jpg"), opts)?;
    if (jpg.width, jpg.height) != (24, 32) || !jpg.orientation_applied {
        return Err("EXIF orientation verification failed".into());
    }
    println!("PASS  worker recovery and EXIF orientation");
    let heic = run(include_bytes!("../tests/data/alpha.heic"), opts)?;
    let tiled = run(include_bytes!("../tests/data/tiles.avif"), opts)?;
    if heic.format != Format::Heic
        || heic.frames[0].pixels[(64, 64)].0 != [85, 128, 171, 0]
        || heic.frames[0].pixels[(65, 64)].0 != [86, 128, 171, 5]
    {
        return Err("HEIC with transparency failed".into());
    }
    println!("PASS  HEIC color and alpha");
    if tiled.format != Format::Avif
        || (tiled.width, tiled.height) != (192, 128)
        || tiled.frames[0].rgba() != heic.frames[0].rgba()
    {
        return Err("AVIF grid verification failed".into());
    }
    println!("PASS  six-tile AVIF and alpha grid");
    for (file, status, reference) in [
        (
            &include_bytes!("../tests/data/pq-grid.avif")[..],
            ColorStatus::PqToSrgb,
            &include_bytes!("../tests/reference/pq-grid.avif.browser")[..],
        ),
        (
            &include_bytes!("../tests/data/hlg.avif")[..],
            ColorStatus::HlgToSrgb,
            &include_bytes!("../tests/reference/hlg.avif.browser")[..],
        ),
    ] {
        let image = run(file, opts)?;
        let actual = image.frames[0].rgba();
        if image.color_management != status
            || actual.len() != reference.len()
            || actual
                .iter()
                .zip(reference)
                .any(|(a, b)| a.abs_diff(*b) > 2)
        {
            return Err("HDR tone mapping check failed".into());
        }
    }
    println!("PASS  PQ and HLG conversion against browser reference");
    println!(
        "All 9 checks passed on {} {}",
        env::consts::OS,
        env::consts::ARCH
    );
    Ok(())
}
