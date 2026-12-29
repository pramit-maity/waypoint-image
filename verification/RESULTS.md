# Browser Image 0.4 verification

This is a small regression suite for a standalone decoder. The sample counts do not estimate the share of all websites or files that will work.

## SVG timeline comparison

The standalone release executable and Chromium 156.0.8078.79 rendered the 16 original fixtures in [tests/svg](../tests/svg) at 0, 125, 250, 500, 625, 750, 1000, 1125, 1500 and 2000 milliseconds. [svg-chromium.csv](svg-chromium.csv) records all 160 comparisons. The Chromium session ran offline, with an sRGB color profile, a transparent background, a 128 × 64 viewport and device scale factor one. The comparison used inline SVG, paused the SVG clock, set its time, then paused and set the current time of CSS animations before each screenshot. The reduced-motion fixture used the matching setting on both sides.

For each timestamp, the Rust CLI rendered the same source with `--svg-time-ms`. Both RGBA buffers were converted to premultiplied values. Each mean absolute error is the sum of absolute channel differences divided by 32,768, counting all four channels of all 8,192 pixels. The final column counts pixels with any channel difference above 16.

| Measurement | Result |
|---|---|
| Exact premultiplied matches | 76 of 160 |
| Mean absolute error across the set | 0.06137 of 255 |
| Largest whole-frame mean absolute error | 0.36432 of 255 |
| Largest individual channel error | 84 of 255 |
| Largest number of pixels above 16 in one frame | 113 of 8,192 |

The largest differences occurred on the curved stroke in css-dash.svg. Whole-frame averages include empty pixels and can hide localized edge differences. These numbers describe the fixtures only. The comparisons cover neither unrestricted CSS nor all browser engines.

The four-second Afterglow scene rendered at 640 × 360 with 240 frames at 60 fps. Decoding its APNG export preserved the frame count, infinite playback and all 240 delays of 50/3 ms. The entire RGBA buffer for frame 60 matched the source frame. A separate Rust test compares eight frames of a 120-frame animated PNG with direct timestamp snapshots. The GIF preview uses 100 frames of 40 ms each, with palette quantization.

## Other Chromium comparisons

I compared the Linux x86-64 release CLI in its seccomp worker with headless Chromium 156.0.8078.79 in an sRGB canvas. The browser ran locally with generated test files. The shipped decoder does not use Chromium.

| Check | Observed result |
|---|---|
| Files in tests/data excluding reference buffers | 50 decoded by the CLI, 39 rendered by Chromium |
| First-frame dimensions and alpha | Equal for all 39 comparable images |
| First-frame displayed pixels | 23 of 39 exact, 34 of 39 within one level per channel |
| Largest absolute color error | 6 of 255 in a98.avif |
| Eight animated files | All 32 frames matched on displayed pixels, dimensions, duration and play count |
| No canvas result from Chromium | Five HEIC files, classic.tiff, four.ff, photo.dds, photo.hdr, pixels.ppm and rgb.qoi |

[chromium.csv](chromium.csv) records one row per input. For the first frame I used the CLI with `--first --rgba` and loaded the original bytes in an HTML image via a data URL. After image decoding I drew it at natural size into a 2D sRGB canvas and read the pixels. The 11 unavailable rows are excluded from comparisons.

[timeline.csv](timeline.csv) records each frame in two animated AVIFs, three GIFs, one APNG, one WebP and one JPEG XL. I used the browser’s WebCodecs ImageDecoder with animation preferred, drew each indexed frame into its own sRGB canvas and compared it to the CLI frame selected with `--frame`. Durations are in microseconds. Zero plays means infinite, otherwise the count includes the first play. These frames overlap the first-frame sample set.

In both comparisons, each straight RGB channel was multiplied by alpha and divided by 255 with rounding to the nearest integer. Alpha itself was unchanged. This compares displayed values and discards hidden colors at zero opacity. Mean error averages all four channels. The samples are deliberately small. These checks do not cover browser layout, resource policy, full SVG animation, display hardware or extended dynamic range.

## New codec and rendering checks

All fixtures were generated from test patterns. The browser comparisons ran on Linux in an sRGB canvas. An unavailable browser result means the canvas harness could not display that sample. HEIC has separate checks.

| Fixture | Independent comparison |
|---|---|
| alpha.heic | Lossless HEVC plus alpha, exact RGBA match against libheif |
| mosaic.heic | 3 × 2 tiles, exact RGBA match against libheif |
| edges.heic | 2 × 3 tiles cropped to 101 × 133, exact match against libheif |
| portrait.heic | Lossy 4:2:0 with a clean aperture, maximum difference 1 compared with libheif using bilinear chroma reconstruction |
| pq.heic | 10-bit PQ, neutral ramp compared to a Chromium rendering of the equivalent AVIF with a tolerance of 4. Chromium could not decode the HEIC itself. |
| tiles.avif | 3 × 2 AV1 grid with an independent alpha grid, exact RGBA match against libavif |
| chroma.avif | 4:2:0 chroma across tile edges, maximum difference 2 compared with libavif |
| crop.avif | Default 128 × 192 rotation matched Chromium exactly. With all apertures enabled, the 109 × 183 crop was checked pixel by pixel against the corresponding coordinates in the source pattern. |
| mirror.avif | Horizontal reflection matched the original pattern after coordinate reversal and matched Chromium |
| pq-grid.avif, hlg.avif and pq.jxl | HDR ramps, each within one channel level of the browser reference |
| p3.avif | Display P3 converted to sRGB, maximum difference 1 against Chromium |

For the lossy HEIC the peak error depends on the reference upsampling filter. The nearest-neighbor reference and centered bilinear decoder visibly differ at high-contrast boundaries. The bilinear comparison above uses matching interpolation. Off-center AVIF clean apertures are ignored by default to reproduce the tested browser result. The optional full-aperture mode uses the crop and rotation geometry. On this fixture a separate libheif decode of the rotated offset crop produced a different raster than the source-coordinate check.

The tests also exercise 8-bit and 16-bit PQ and HLG PNG and APNG images generated in memory, a Radiance RGBE highlight ramp, white-level and mapping controls, tile reference and dimension errors, stream limits, PNG rows, progressive JPEG previews, GIF first-frame previews, SVG motion along paths, local timing targets and spline easing. These checks do not cover all encoders or displays.

### Fixture provenance

The Rust example `make_patterns` writes four synthetic PNGs into an existing empty folder. Use `cargo run --locked --example make_patterns -- <directory>`. Reference generation used libheif with x265 and libde265, libavif with AV1, and cjxl. The PNGs in `tests/reference` are independent decoded outputs or the original opaque pattern. Files ending in `.browser` are raw RGBA canvas readbacks for the corresponding HDR images. The encoders and Chromium are only needed to recreate the reference files. Running the Rust tests uses the bundled bytes.

### Implementation references

The transfer functions and reference white are based on [CSS Color HDR](https://www.w3.org/TR/css-color-hdr-1/). The SDR curve uses an analytical quadratic inverse informed by the [reference-white mapping in Skia](https://skia.googlesource.com/skia/%2B/d256d1a363553d7360e03aa4b0826c7e08e6de9d/src/codec/SkHdrAgtm.cpp). The AVIF adapter uses the [AV1 image format](https://aomediacodec.github.io/av1-avif/index.html) and the default clean aperture behavior follows [Blink’s AVIF decoder](https://chromium.googlesource.com/chromium/src/%2B/ff5d6077839fe16c5a01a6ef6c2e796efdee1b0b/third_party/blink/renderer/platform/image-decoders/avif/avif_image_decoder.cc). PNG color metadata follows [PNG Third Edition](https://www.w3.org/TR/png-3/).

## Rust tests and references

The 126 tests comprise 24 SVG animation tests, three HDR unit tests, 27 modern codec tests, 31 decoder tests, seven CLI tests, 27 feature and worker tests, and seven data URL, discrete animation and 16-bit APNG tests. Run `cargo test --locked` and `cargo test --release --locked` from the crate directory. The embedded self-test runs nine checks through the executable’s own worker without writing any files.

- The .ref files contain raw RGBA8 pixels. Animation references concatenate full frames in display order. Pillow supplied the reference conversions for the standard fixtures. ImageMagick and FFmpeg supplied additional encodings.
- The animated AVIF samples were encoded with avifenc and decoded independently through Pillow. The JPEG XL reference was decoded by djxl. All three four-frame sequences match their raw reference bytes, including transparency. The test durations are 30, 90, 130 and 180 milliseconds.
- Embedded ICC tests compare with LittleCMS through Pillow. The allowed maximum differences are one channel level for the RGB PNG, JPEG and WebP, six for the AVIF and nine for grayscale. Mean absolute error must stay below half a level per channel and alpha must remain unchanged.
- The 16-bit APNG tests construct frames in memory and check rounded normalization, alpha blending, subframe offsets, disposal, poster exclusion, frame limits and fractional timing. The SVG tests check individual pixels at selected times. The GIF playback example is a visual preview.
- Negative tests cover corrupt and truncated inputs, malformed sample tables, resource limits, disallowed SVG elements, output collisions, timeout handling and processing a good image after a failed decode.

## Platform evidence

Linux x86-64 ran the test suite, CLI self-test and reference comparisons. Rust 1.100.1 built the Windows x64 executable and compiled the tests for the Windows GNU target. The Windows executable was cross-compiled only. Native execution and enforcement of Job Object and Low Integrity restrictions remain unverified. The included PowerShell instructions run a local smoke test.

No exhaustive conformance, long-running fuzz campaign, independent sandbox audit or performance qualification has been completed.
