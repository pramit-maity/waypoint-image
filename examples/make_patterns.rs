//! Generate synthetic input patterns for external HEIF / AVIF reference encoders.
use std::{env, fs::File, path::PathBuf};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or("provide output directory")?);
    for (name, w, h, alpha, wide) in [
        ("tiles", 192, 128, true, false),
        ("opaque", 192, 128, false, false),
        ("ramp", 128, 64, false, true),
        ("portrait", 101, 133, false, false),
    ] {
        let mut out = png::Encoder::new(File::create_new(dir.join(format!("{name}.png")))?, w, h);
        out.set_color(if alpha {
            png::ColorType::Rgba
        } else {
            png::ColorType::Rgb
        });
        if wide {
            out.set_depth(png::BitDepth::Sixteen);
        }
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if wide {
                    let value = ((x * 65535 + 63) / 127) as u16;
                    for sample in if y < 32 {
                        [value; 3]
                    } else {
                        [value, value / 2, value / 4]
                    } {
                        data.extend_from_slice(&sample.to_be_bytes());
                    }
                } else {
                    data.extend_from_slice(&[
                        (x * 255 / (w - 1)) as u8,
                        (y * 255 / (h - 1)) as u8,
                        ((x / 64 + 3 * (y / 64)) * 39 + 15) as u8,
                    ]);
                    if alpha {
                        data.push(((x * 5 + y * 3) % 256) as u8);
                    }
                }
            }
        }
        out.write_header()?.write_image_data(&data)?;
    }
    Ok(())
}
