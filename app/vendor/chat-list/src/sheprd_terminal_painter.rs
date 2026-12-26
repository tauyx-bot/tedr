// Modified for tedr: only the texture preparation used by math.
use gpui::RenderImage;
use image::{Frame, RgbaImage, imageops::FilterType};
const MAX_TEXTURE_SIDE: u32 = 4096;
pub(crate) fn fit_bgra(mut pixels: RgbaImage) -> RgbaImage {
    let (width, height) = pixels.dimensions();
    if width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
        let scale = f64::from(MAX_TEXTURE_SIDE) / f64::from(width.max(height));
        let fit = |side: u32| ((f64::from(side) * scale).round() as u32).clamp(1, MAX_TEXTURE_SIDE);
        pixels = image::imageops::resize(&pixels, fit(width), fit(height), FilterType::Triangle);
    }
    for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
        pixel.swap(0, 2);
    }
    pixels
}
pub(crate) fn texture(pixels: RgbaImage) -> RenderImage {
    RenderImage::new(vec![Frame::new(pixels)])
}
