//! Encode the actual decoded SVG frames as a looping GIF for quick inspection.
use browser_image::{Result, decode};
use image::{
    Delay, Frame,
    codecs::gif::{GifEncoder, Repeat},
};
use std::fs::File;
fn main() -> Result<()> {
    let animation = decode(include_bytes!("orbit.svg"))?;
    let mut writer = GifEncoder::new_with_speed(File::create_new("orbit-preview.gif")?, 10);
    writer.set_repeat(Repeat::Infinite)?;
    for f in animation.frames {
        let delay = Delay::from_numer_denom_ms(f.delay_ms_num, f.delay_ms_den);
        writer.encode_frame(Frame::from_parts(f.pixels, 0, 0, delay))?
    }
    Ok(())
}
