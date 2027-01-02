![Waypoint Image decoder · component 05 · 0.6.0 · Encoded bytes → Decode worker → First frame](media/route.svg)

[Waypoint Browser](https://github.com/pramit-maity/waypoint-browser)  ·  [Where this fits](https://github.com/pramit-maity/waypoint-browser/tree/0.8.0/components/browser-image)  ·  [Source](src/worker.rs)  ·  [Why Rust](#why-rust)  ·  [Try it](#try-it)  ·  [Contribute](CONTRIBUTING.md)  ·  [License](LICENSE)

# Image decoder

**[Release 0.6.0](https://github.com/pramit-maity/waypoint-image/releases/tag/0.6.0)** · [Windows setup](https://github.com/pramit-maity/waypoint-image/releases/download/0.6.0/waypoint-image-0.6.0-Setup-x64.exe) · [Linux package](https://github.com/pramit-maity/waypoint-image/releases/download/0.6.0/waypoint-image-0.6.0-amd64.deb) · [Source](https://github.com/pramit-maity/waypoint-image/releases/download/0.6.0/waypoint-image-0.6.0-source.zip)

The worker isolation code now supports separate CPU budgets for still images and sequential media frames. The existing image CLI keeps its original role. Video playback requires the desktop media worker.

**Decode images in a separate worker.** When a page needs an image, the host sends bytes and decode options to a worker. The worker returns a bounded frame. The desktop bridge converts that result to PNG for the page painter.

![Reference image supplied with the decoder examples](examples/expected.png)

*Reference image supplied with the decoder examples.*

## Why Rust

**How much memory should a single picture be allowed to use?**

An image can have a small file size and enormous pixel dimensions. [`Limits`](src/lib.rs) gives input bytes, dimensions, pixel count, frame count and retained output bytes separate budgets. The decoder reports a limit violation separately from an invalid or unsupported file.

The [worker](src/worker.rs) receives a bounded message and returns owned frame data. Most of the crate denies unsafe Rust. The AV1 and operating-system adapters explicitly allow it, giving reviewers concrete places to check the low-level interfaces.

### Why it matters

The host can stop a worker that runs too long. A page can display the decoded frame after the worker exits because the host owns the returned data.

## Try it

From this repository’s root, use Rust 1.100.1 with Cargo and the platform build tools. The first build needs registry access.

```sh
cargo run --locked --bin imgdecode -- --demo --png sample.png
```

Inspect the PNG, then run `cargo run --locked --bin imgdecode -- --self-test` to exercise the local checks. The SVG examples also include timelines for offline export.

Run the library tests with `cargo test --locked --lib`.

## Limits in 0.6.0

The browser displays the first frame in SDR. The standalone decoder includes animation, SVG timeline and HDR conversion tools. Those capabilities do not give the desktop continuous playback or HDR output. Process isolation remains limited.

## Read the code

Start with [`src/worker.rs`](src/worker.rs) and [`src/motion.rs`](src/motion.rs). The [original component guide](COMPONENT.md) preserves earlier examples and verification notes. Its references to bundled executables and previous version numbers describe the earlier distribution. This repository contains source.

## Contributing

Contributions are welcome. Add a tiny fixture with an oversized dimension and assert that the decoder reports a limit error. Avoid allocating an oversized image to construct the test.

[Contribution guide](CONTRIBUTING.md) · [Report an issue](https://github.com/pramit-maity/waypoint-image/issues) · [License](LICENSE)

**[Waypoint Community License 1.0](LICENSE)** · You can build, modify, contribute and share original Waypoint code for free with credit. Identify your changes and keep the license. Selling copies or including them in a paid product requires separate written permission. You may only claim authorship of your own work. This is a source-available license. Separate licenses continue to govern third-party material.

See this component in the [Waypoint 0.8.0 source tree](https://github.com/pramit-maity/waypoint-browser/tree/0.8.0/components/browser-image).

[← Text and fonts](https://github.com/pramit-maity/waypoint-text)  ·  [All twelve components](https://github.com/pramit-maity/waypoint-browser#components)  ·  [Page layout →](https://github.com/pramit-maity/waypoint-layout)
