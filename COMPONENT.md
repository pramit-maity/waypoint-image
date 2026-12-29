# Browser Image · Component 5 · v0.4.0

A standalone Rust library and command-line decoder for a desktop browser. It accepts bytes or a reader and returns full RGBA frames. The browser loader, HTML parser, CSS engine and text engine stay separate.

Version 0.4 adds CSS keyframes, SVG path morphs, motion paths, synchronized animation clocks and full-color animated PNG export. The [verification report](verification/RESULTS.md) includes comparisons with Chromium. This is a development build.

## Windows x64 quick start

Extract the ZIP, open PowerShell in the browser-image folder and run

```powershell
.\imgdecode.exe --self-test
if ($LASTEXITCODE -ne 0) { throw "The decoder failed its local checks." }
.\imgdecode.exe --demo --png .\sample.png
Start-Process .\sample.png
.\imgdecode.exe .\examples\afterglow.svg --svg-fps 60 --apng .\flight.png
```

The self-test runs nine checks including CSS motion, color and path interpolation with built-in fixtures and prints the worker mode. It writes no files. The demo rasterizes the built-in lake scene to a 1200 × 675 PNG. Compare it with the reference in `examples/expected.png`. The executable is an unsigned x86-64 Windows build. It contains the three SVG fonts and needs no Rust installation to run. It does not start a GUI or contact the internet.

Open the resulting flight.png in an animation-capable browser. A still-image viewer may show only the first frame. The SVG example also opens directly in a browser, which then uses its own SVG engine.

With a filename and no output flags, the program prints JSON metadata. Use a new path for every output. The program refuses to overwrite existing files or reuse an existing frame directory.

```powershell
.\imgdecode.exe .\tests\data\alpha.heic --png heic.png --json -
.\imgdecode.exe .\tests\data\tiles.avif --png six-tiles.png
.\imgdecode.exe .\tests\data\pq-grid.avif --tone-map auto --png mapped.png --json -
.\imgdecode.exe .\tests\data\pq-grid.avif --tone-map clip --png clipped.png
.\imgdecode.exe .\tests\data\anim-alpha.avif --frames avif-frames --json avif.json
.\imgdecode.exe .\tests\data\move.jxl --frame 2 --png jxl-frame.png
.\imgdecode.exe .\examples\orbit.svg --svg-time-ms 500 --png orbit.png
.\imgdecode.exe .\tests\data\a98.png --png srgb.png --json -
.\imgdecode.exe .\tests\data\rotated.jpg --png upright.png --json details.json
.\imgdecode.exe .\tests\data\move.webp --frames animation --json timing.json
.\imgdecode.exe .\tests\data\move.gif --frame 2 --png third.png
.\imgdecode.exe .\examples\lake.svg --svg-width 640 --png small.png
.\imgdecode.exe .\tests\data\alpha.png --rgba pixels.rgba
.\imgdecode.exe --help
```

A single dash as the input reads binary stdin. Use `--json -` for metadata on stdout. Diagnostic messages go to stderr. `--frame` starts at 0. `--first` returns a single preview frame. Some codecs still need the complete input. `--no-orient` leaves the stored orientation unchanged when EXIF orientation is available. The `--max-pixels`, `--max-frames` and `--max-mib` options lower the default limits. Use `--timeout-ms` to change the default 20-second worker deadline. The file argument is always a local path. To decode a literal image data URL, supply its bytes on stdin or through the Rust API.

## What the decoder supports

| Input | Behavior |
|---|---|
| PNG | RGB, RGBA, grayscale, 16-bit normalization, palettes, interlacing and chunk CRC checks |
| APNG | Composited animation frames, delays and play count for supported 8-bit and 16-bit animations |
| JPEG | Baseline, progressive, CMYK conversion and EXIF orientation |
| GIF | Full frames with disposal, delays and normalized play count |
| WebP | Lossy and lossless still images, alpha and animation |
| AVIF | Still AV1, tiled grids, alpha grids, clean aperture, rotation, mirroring and non-fragmented `avis` sequences, matching alpha tracks, 8/10/12-bit samples, common chroma layouts and matrices |
| HEIC / HEIF | Primary HEVC still image, grid assembly, transparency, container transforms and embedded color metadata |
| JPEG XL | Still and animated decoding through jxl-oxide, including frame durations and loop count |
| SVG and SVGZ | UTF-8 vectors, gradients, local references, bundled text fonts, embedded image data, optional width, sampled SMIL and CSS animations, timed snapshots and reduced motion |
| BMP, ICO, TIFF, QOI, PNM, Radiance HDR, farbfeld and DDS | Supported variants of each, with an individual image returned |

The output always uses 8 bits per channel. For a 16-bit grayscale value of 32768 the normalized output is 128. Alpha is unassociated, also called straight alpha. The pixel order is R, G, B, A. Rows start at the top left and have no padding. Compositors using premultiplied alpha should convert when uploading the pixels.

Image data URLs accept base64 and percent-encoded bodies. The decoder identifies data by content. It does not implement HTTP MIME policy. Use the browser's resource loading policy to decide which response bodies can be passed in.

## Rust integration

In a future browser's Cargo manifest, point to the extracted source directory.

```toml
[dependencies]
browser-image = { path = "../browser-image" }
```

For web content, bundle this version of the executable with the browser. Resolve its absolute path in the application installation directory. Never let a URL, page or user-supplied image select the program. Apply the loader’s MIME and origin rules first. Run this blocking call on a background thread.

```rust
use browser_image::{DecodedImage, Options, Result, decode_isolated};
use std::{path::Path, time::Duration};

fn web_image(worker: &Path, response_body: &[u8]) -> Result<DecodedImage> {
    decode_isolated(worker, response_body, Options::default(), Duration::from_secs(20))
}
```

For trusted test data you can also decode in the current process.

```rust
use browser_image::{DecodedImage, Options, Result, decode_with};

fn first_frame(trusted_bytes: &[u8]) -> Result<DecodedImage> {
    decode_with(trusted_bytes, Options {
        first_only: true,
        ..Options::default()
    })
}
```

Use `decode(bytes)` to include all supported animation frames. Use `decode_reader(reader, options)` to read up to the configured input limit plus one byte for overflow detection. The reader is buffered into memory before decoding. For runnable pixel access see `examples/read_pixels.rs`.

- `image.frames[i].rgba()` gives a borrowed byte slice. The first channel of pixel (x, y) is at byte offset `4 * (y * width + x)`.
- `image.info()` reports the detected format, dimensions, frame count, EXIF treatment, byte sizes, transparency, timing, color handling and worker mode.
- Each frame is already composited on a full image canvas. Use its delay numerator divided by its denominator for milliseconds. A zero delay is preserved. The future playback scheduler can decide how to handle it.
- `plays` is the total number of plays. Zero means endless looping. GIF counts additional repeats, so the decoder adds the initial play. A GIF without the repeat extension plays once. Most still images return `None`. A preview's frame count only describes decoded frames.
- `frame.write_png(writer)` creates a new PNG of that frame. It does not carry the original EXIF or profiles forward.

### Progressive previews

Create an `ImageStream` for one resource and use `push(&chunk)` as data arrives. Request `preview_isolated(worker, timeout)` occasionally from a background thread. A preview can fail while the response is incomplete. Continue receiving the data and always call `finish_isolated(worker, timeout)` when the response ends. Discard any provisional image if the final decode fails. An input limit violation makes the stream unusable.

```rust
use browser_image::{ImageStream, DecodedImage, Options, Result};
use std::{path::Path, time::Duration};

fn progressive(worker: &Path, chunks: impl Iterator<Item = Vec<u8>>,
               mut paint: impl FnMut(&DecodedImage)) -> Result<DecodedImage> {
    let mut image = ImageStream::new(Options::default());
    let timeout = Duration::from_secs(20);
    let mut next = 64 * 1024;
    for chunk in chunks {
        image.push(&chunk)?;
        if image.received() >= next {
            if let Ok(preview) = image.preview_isolated(worker, timeout) {
                paint(&preview);
            }
            next = image.received().saturating_mul(2);
        }
    }
    image.finish_isolated(worker, timeout)
}
```

Previews use complete progressive JPEG scans, complete rows of non-interlaced static PNGs or a completed GIF frame. Unavailable PNG rows remain transparent. Other formats attempt first-frame decoding. Each request re-reads the buffered prefix in a new worker. Limit preview frequency and concurrent requests. The in-process `preview()` and `finish()` variants are for trusted input.

## HEIF and AVIF composition

The decoder follows the primary item and its tile references, validates geometry and assembles the original sample planes before interpolating chroma. It trims overhanging tiles at the right and bottom edges. An auxiliary alpha grid can have a different tiling arrangement if its final dimensions match. The decoder checks each grid against the configured resource limits and permits up to 4,096 tiles. Nested grids, overlay derivations, unsupported extent construction methods and missing picture data can return errors.

By default, AVIF uses a clean aperture only when it starts at the top left. For an offset aperture this can display pixels outside the intended crop. Use `--all-avif-crops` or `Options::all_avif_crops` to honor valid offset apertures. HEIC applies the declared aperture. Before sharing an export, inspect the actual image bounds. `--no-orient` disables rotation and mirroring. The orientation metadata expresses the equivalent EXIF transform.

## HDR and color management

The public pixel format remains straight RGBA8. The default output is intended for an SDR sRGB display. The decoder supports PQ and HLG transfers in tagged AVIF, HEIC, JPEG XL, PNG and APNG data. Radiance RGBE uses linear samples. Supported HDR sources are converted to linear light before compression and sRGB encoding. For 16-bit APNG, compositing uses 16-bit channels. Alpha is not tone-mapped.

| Option | Effect |
|---|---|
| `--tone-map auto` | Compress highlights with a smooth curve based on the maximum linear channel and a nominal 1,000-nit source |
| `--tone-map clip` | Clip linear values after conversion for comparison |
| `--tone-map off` | Inspect quantized source transfer values without HDR conversion |
| `--sdr-white 203` | Set reference white between 80 and 500 nits for PQ and HLG conversion |

The library exposes `ToneMap::{Auto, Clip, Off}` and `Options::sdr_white_nits`. The JSON `color_management` field reports `pq_to_srgb`, `hlg_to_srgb`, `linear_to_srgb`, `hdr_unmapped`, `wide_gamut_to_srgb`, `icc_to_srgb`, `jxl_to_srgb` or `assumed_srgb`. The statuses `invalid_profile` and `unsupported_profile` indicate fallback pixels. Some malformed profiles fail in the codec. RGB and grayscale ICC conversion uses moxcms. Supported CMYK JPEG profiles use the original ink samples. Explicit video color metadata can select Display P3 or BT.2020 primaries. HDR output surfaces, gain-map reconstruction, arbitrary display profiles and dynamic mastering adjustments remain open.

## SVG animation

The image decoder builds a shared timeline for CSS and SVG animation. The output is a sequence of full RGBA8 frames with rational delays and a play count. The host browser schedules playback. Sampling at 60 fps sets the spacing between frames. Rendering time depends on scene complexity and the machine.

### Try the animated scene

The four-second source in `examples/afterglow.svg` combines a rotating balloon, animated gradient, shooting star drawn with stroke dashes, a morphing bird silhouette, drifting clouds and reflected light. Each command below needs a new output name.

```powershell
.\imgdecode.exe .\examples\afterglow.svg --svg-fps 60 --apng .\sunset.png
.\imgdecode.exe .\examples\afterglow.svg --svg-time-ms 880 --png .\meteor.png
.\imgdecode.exe .\examples\afterglow.svg --reduced-motion --png .\still.png
.\imgdecode.exe .\examples\afterglow.svg --svg-fps 120 --svg-duration-ms 1000 --frames .\first-second
```

| Option | Rust field | Behavior |
|---|---|---|
| `--svg-fps N` | `svg_fps` | Request 1 through 120 samples per second. The default stays at 25. The frame count rounds up and the delay divides the full interval evenly. |
| `--svg-time-ms N` | `svg_time_ms` | Seek to an absolute time, including later repetitions. Return one frame with no loop. |
| `--svg-duration-ms N` | `svg_duration_ms` | Export a single clip starting at time zero. Useful for long or mismatched periods. |
| `--reduced-motion` | `reduced_motion` | Apply supported reduced-motion rules and freeze at time zero or the explicit snapshot time. |
| `--apng PATH` | `DecodedImage::write_apng` | Save all animated canvases with their play count and exact delays. Reject a still image or a delay that cannot fit APNG's 16-bit numerator and denominator. |

```rust
use browser_image::{Options, Result, decode_with};

fn preview(trusted_svg: &[u8]) -> Result<Vec<u8>> {
    let animation = decode_with(trusted_svg, Options {
        svg_fps: 60,
        svg_duration_ms: Some(1_000),
        ..Options::default()
    })?;
    let mut png = Vec::new();
    animation.write_apng(&mut png)?;
    Ok(png)
}
```

### Supported animation features

- CSS supports `@keyframes`, shorthand, longhands, multiple animations, basic selectors, inline styles, simple custom properties, implicit endpoints and per-keyframe easing. Timing includes negative delays, pause, direction, alternate, iteration counts, fill modes, cubic Bézier curves, steps and piecewise `linear()`.
- The 2D transform code supports translation, rotation, scale, skew, matrix lists and individual translate, rotate and scale properties. It supports origins based on the view box and common fill boxes. Offset paths accept a static CSS `path()` with animated distance, rotation and a fixed anchor.
- SMIL supports `animate`, `animateColor`, `animateTransform`, `animateMotion`, `set`, local `href` targets and `mpath`. It accepts begin and end references, offsets, repeat durations, fractional counts, additive and accumulated values, paced numeric sequences, key points and key splines.
- Compatible path command lists and polygon points interpolate. Colors include alpha. Stroke drawing, gradient stops, selected filter attributes and numeric lengths can animate. Geometry uses the source coordinate system.
- Independent, continuously repeating tracks with integer millisecond periods share a common loop. Alternate direction doubles a track's period. Positive lead-ins and mixed finite and infinite timelines export a single pass through the introduction and one combined cycle. Use absolute snapshots for subsequent time points. The final output frame begins one sample before the clip ends. Use a snapshot at the exact end to inspect a frozen endpoint.

### Scope and limits

Up to 256 animation tracks, 1,024 keyframes per track and 262,144 total coordinate and value entries are allowed. The default retained-frame and memory budgets still apply. A 640 × 360 four-second clip sampled at 60 fps retains about 211 MiB before codec scratch space. Choose a shorter clip, smaller width or a snapshot for larger scenes.

This is an image renderer. It does not run JavaScript, DOM events, the Web Animations API, scroll timelines, interactive transitions or 3D transforms. Complex CSS cascade and inheritance, variables, unit conversion, media conditions, group bounds and transform-list decomposition are partial. Unmatched morph commands switch discretely. Some unsupported CSS is ignored and unsupported SMIL can return a decoding error. Fractional-millisecond periods are rounded for loop planning. Nested images use their first frame. The bundled fonts cover Latin, Bengali and Devanagari. External image loads, DTDs, scripts and foreign objects stay disabled.

## Process isolation and limits

The CLI starts a fresh worker for each decode. The parent owns file access and checks the size, dimensions, timing and frame count of the response. The worker receives bytes through a pipe. A failed or timed-out request ends without retrying in the parent. `decode`, `decode_with` and `decode_reader` run in-process and bypass the worker.

- On Linux x86-64 the worker applies a seccomp allowlist, a 1 GiB address-space limit and 15 seconds of CPU time. The worker fails if the filter cannot be installed.
- On Windows the parent assigns a Job Object with a 1 GiB process memory cap, a single-process limit and cleanup on close. The child requests Low Integrity. This path was cross-compiled only. It does not provide an AppContainer or guarantee denial of network and file reads.
- On other targets the worker uses a separate process and deadline only. Before deployment, review inherited handles, OS permissions, global concurrency and memory budgets, then test each target under its intended browser sandbox.

Default limits are 64 MiB of input, 16,384 pixels per side, 32 million pixels per frame, 256 frames and 256 MiB of retained RGBA. Worker options may only lower these ceilings. Codec scratch space and the parent’s copy can increase peak memory. SVG caps expanded XML at 8 MiB, 100,000 nodes and three embedded image levels. The final decode retains every requested frame. Very long animations may need a first-frame preview or a future playback API that releases earlier frames.

## Remaining coverage

HEIC sequences and collections expose at most a primary still. Fragmented movies, some image derivations and metadata, unusual color spaces, multipage TIFF and full SVG semantics remain outside tested support. Formats may have variants that fail, render differently or exceed the budgets. Some invalid image data is deliberately rejected. This component does not fetch web pages, execute scripts, schedule playback or composite the page.

## Build and repeat the checks

A recent stable Rust toolchain and Cargo are needed to rebuild. Rust 1.100.1 was used here. Cargo downloads locked dependencies on the first build unless cached.

```powershell
cargo test --locked
cargo test --release --locked
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --example read_pixels
cargo run --release --locked --example playback
cargo run --release --locked --example afterglow
cargo run --release --locked -- --self-test
cargo run --release --locked -- --demo --png rebuilt.png
```

The afterglow example writes a 100-frame, 25 fps GIF preview using one shared palette. The playback example writes a looping GIF from the 50 decoded frames of the bundled orbit SVG. Choose a clean working directory for new outputs. The 126 tests cover pixel values, animation, limits, color profiles, CLI behavior and worker recovery. See [verification/RESULTS.md](verification/RESULTS.md) for evidence and test boundaries.

The application, library, examples and tests are written in Rust. Image codecs include image, png, gif, resvg, jxl-oxide, avif-parse, rav1d and heic-rs. The AV1 adapter and operating system calls contain scoped unsafe Rust. External rav1d assembly is disabled. Building and running use compiler tools and system libraries. The Windows executable needs no additional image codec DLLs. Reference encoders, other browsers and fixture creation tools are separate from the decoder.

Use the library and executable from the same release. Version 0.4 changes the private worker arguments and adds fields to Options. If updating a struct literal, prefer `..Options::default()` for optional fields.

The CLI and tests ran on Linux x86-64. The Windows x64 executable and tests were cross-compiled for `x86_64-pc-windows-gnu`. Native Windows execution remains unverified. Third-party credits are in `notices/THIRD-PARTY.txt` and `fonts/LICENSE.txt`.
