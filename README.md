![Waypoint Image decoder · component 05 · 0.5.0 · Encoded bytes → Decode worker → First frame](media/route.svg)

[Waypoint Browser](https://github.com/pramit-maity/waypoint-browser)  ·  [Where this fits](https://github.com/pramit-maity/waypoint-browser/tree/v0.5.0/components/browser-image)  ·  [Source](src/worker.rs)  ·  [Try it](#try-it)

# Image decoder

**Decode images in a separate worker.** When a page needs an image, the host sends bytes and decode options to a worker. The worker returns a bounded frame. The desktop bridge converts that result to PNG for the page painter.

![Reference image supplied with the decoder examples](examples/expected.png)

*Reference image supplied with the decoder examples.*

## Try it

From this repository’s root, use Rust 1.100.1 with Cargo and the platform build tools. The first build needs registry access.

```sh
cargo run --locked --bin imgdecode -- --demo --png sample.png
```

Inspect the PNG, then run `cargo run --locked --bin imgdecode -- --self-test` to exercise the local checks. The SVG examples also include timelines for offline export.

Run the library tests with `cargo test --locked --lib`.

## Why Rust here

Rust slices carry lengths into the decoders. Owned pixel buffers make it clear which stage can modify a frame. The separate process gives the host a way to stop work that exceeds its budget.

## Limits in 0.5.0

The browser displays the first frame in SDR. The standalone decoder includes animation, SVG timeline and HDR conversion tools. Those capabilities do not give the desktop continuous playback or HDR output. Process isolation remains limited.

## Read the code

Start with [`src/worker.rs`](src/worker.rs) and [`src/motion.rs`](src/motion.rs). The [original component guide](COMPONENT.md) preserves earlier examples and verification notes. Its references to bundled executables and previous version numbers describe the earlier distribution. This repository contains source.

**AI-assisted development** · Waypoint used AI assistance for implementation, integration and documentation. This component is the `v0.5.0` snapshot of the matching folder in the browser repository.

[← Text and fonts](https://github.com/pramit-maity/waypoint-text)  ·  [All twelve components](https://github.com/pramit-maity/waypoint-browser#components)  ·  [Page layout →](https://github.com/pramit-maity/waypoint-layout)
