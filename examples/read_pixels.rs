//! Integration example. Replace the byte slice with a response body.
use browser_image::{Options, Result, decode_with};

fn main() -> Result<()> {
    let body = include_bytes!("../tests/data/alpha.png");
    let opts = Options {
        first_only: true,
        ..Options::default()
    };
    let image = decode_with(body, opts)?;
    let stride = image.width as usize * 4;
    let pixels = image.frames[0].rgba();
    assert_eq!(pixels.len(), stride * image.height as usize);
    let (x, y) = (3, 2);
    let offset = y * stride + x * 4;
    let pixel = &pixels[offset..offset + 4];
    println!(
        "{} x {}, pixel ({x}, {y}) = {pixel:?}",
        image.width, image.height
    );
    Ok(())
}
