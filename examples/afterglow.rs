//! Playable preview of the exact frames from the Rust SVG decoder.
//! Use a shared palette to avoid frame-to-frame gradient flicker.
use browser_image::decode;
use color_quant::NeuQuant;
use gif::{Encoder, Frame, Repeat};
use std::{borrow::Cow, fs::File};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scene = decode(include_bytes!("afterglow.svg"))?;
    assert_eq!(
        (scene.width, scene.height, scene.frames.len(), scene.plays),
        (640, 360, 100, Some(0))
    );
    let training: Vec<_> = scene
        .frames
        .iter()
        .step_by(20)
        .flat_map(|f| f.rgba().iter().copied())
        .collect();
    let map = NeuQuant::new(5, 255, &training);
    let mut colors = map.color_map_rgb();
    colors.extend([0; 3]);
    let (w, h) = (scene.width as u16, scene.height as u16);
    let mut file = File::create_new("afterglow.gif")?;
    let mut enc = Encoder::new(&mut file, w, h, &colors)?;
    enc.set_repeat(Repeat::Infinite)?;
    let mut prev = vec![255; usize::from(w) * usize::from(h)];
    for f in scene.frames {
        assert_eq!((f.delay_ms_num, f.delay_ms_den), (40, 1));
        let mut buf = Vec::with_capacity(prev.len());
        for (p, old) in f.rgba().as_chunks::<4>().0.iter().zip(prev.iter_mut()) {
            let index = map.index_of(p) as u8;
            buf.push(if *old == index { 255 } else { index });
            *old = index;
        }
        enc.write_frame(&Frame {
            width: w,
            height: h,
            delay: 4,
            transparent: Some(255),
            dispose: gif::DisposalMethod::Keep,
            buffer: Cow::Borrowed(&buf),
            ..Frame::default()
        })?;
    }
    Ok(())
}
