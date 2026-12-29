// Modified for tedr from sheprd-gpui/chat/visual.rs and chat/view/viewer.rs.
// A decoded, bounded first frame only. Never give a source string to GPUI.
use gpui::*;
use image::{ImageFormat, ImageReader, Limits};
use std::{io::Cursor, sync::Arc};

const MARGIN: f32 = 32.;
const BOTTOM_MARGIN: f32 = 54.;
const MAX_ZOOM: f32 = 2.;
const MAX_IMAGE_SIDE: u32 = 8192;
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerAction {
    Close,
    Step(bool),
}

impl ViewerAction {
    pub fn from_key(key: &Keystroke) -> Option<Self> {
        if key.modifiers.modified() {
            return None;
        }
        match key.key.as_str() {
            "escape" => Some(Self::Close),
            "left" => Some(Self::Step(false)),
            "right" => Some(Self::Step(true)),
            _ => None,
        }
    }
}

#[core::prelude::v1::test]
fn viewer_only_browses_with_unmodified_keys() {
    let action = |key| ViewerAction::from_key(&Keystroke::parse(key).unwrap());
    assert_eq!(action("escape"), Some(ViewerAction::Close));
    assert_eq!(action("left"), Some(ViewerAction::Step(false)));
    assert_eq!(action("right"), Some(ViewerAction::Step(true)));
    for key in ["ctrl-left", "alt-right", "shift-escape", "ctrl-c", "up"] {
        assert_eq!(action(key), None, "{key}");
    }
}

#[derive(Clone)]
pub struct Picture {
    texture: Arc<RenderImage>,
    width: f32,
    height: f32,
}
impl Picture {
    pub fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
    pub fn release(self, cx: &mut App) {
        cx.drop_image(self.texture, None);
    }
    pub fn decode(mime: &str, bytes: &[u8]) -> Option<Self> {
        Self::read(mime, bytes, true)
    }
    pub fn preview(mime: &str, bytes: &[u8]) -> Option<Self> {
        Self::read(mime, bytes, false)
    }
    fn read(mime: &str, bytes: &[u8], thumbnail: bool) -> Option<Self> {
        if bytes.len() > 3 * 1024 * 1024 || bytes.len() < 12 {
            return None;
        }
        let format = image::guess_format(bytes).ok()?;
        if !matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
        ) || format.to_mime_type() != mime
        {
            return None;
        }
        let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
            .into_dimensions()
            .ok()?;
        if width == 0
            || height == 0
            || width > MAX_IMAGE_SIDE
            || height > MAX_IMAGE_SIDE
            || u64::from(width) * u64::from(height) > 4_194_304
        {
            return None;
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_IMAGE_SIDE);
        limits.max_image_height = Some(MAX_IMAGE_SIDE);
        limits.max_alloc = Some(MAX_DECODE_BYTES);
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        reader.limits(limits);
        let decoded = reader.decode().ok()?;
        if decoded.width() != width || decoded.height() != height {
            return None;
        }
        let pixels = if thumbnail && (width > 312 || height > 200) {
            decoded.thumbnail(312, 200)
        } else {
            decoded
        };
        let pixels = crate::terminal_painter::fit_bgra(pixels.into_rgba8());
        let (width, height) = pixels.dimensions();
        let texture = crate::terminal_painter::texture(pixels);
        Some(Self {
            texture: Arc::new(texture),
            width: width as f32,
            height: height as f32,
        })
    }
    fn fit(&self, w: f32, h: f32, zoom: f32) -> (f32, f32) {
        let scale = (w / self.width).min(h / self.height).min(zoom);
        (self.width * scale, self.height * scale)
    }
    pub fn thumbnail(&self) -> impl IntoElement + use<> {
        let (w, h) = self.fit(156., 100., 1.);
        img(self.texture.clone())
            .w(px(w))
            .h(px(h))
            .max_w_full()
            .rounded_md()
            .object_fit(ObjectFit::Contain)
    }
    pub fn overlay(&self, bounds: Bounds<Pixels>, background: u32, toolbar: Div) -> Stateful<Div> {
        let room_w = (f32::from(bounds.size.width) - 2. * MARGIN).max(1.);
        let room_h = (f32::from(bounds.size.height) - MARGIN - BOTTOM_MARGIN).max(1.);
        let (w, h) = self.fit(room_w, room_h, MAX_ZOOM);
        let picture = img(self.texture.clone())
            .debug_selector(|| "chat-viewer-picture".into())
            .id(("chat-viewer-image", self.texture.id.0))
            .w(px(w))
            .h(px(h))
            .rounded_md()
            .shadow_lg();
        div()
            .id("chat-viewer")
            .debug_selector(|| "chat-viewer".into())
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba((background << 8) | 0xec))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(picture)
            .child(
                toolbar
                    .id("chat-viewer-controls")
                    .absolute()
                    .bottom(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, ImageFormat, Picture};
    // chat/tests/viewer.rs: png and a_clicked_picture_opens_large_and_closes.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(width, height, image::Rgba([30, 120, 200, 255]))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }
    #[test]
    fn timeline_thumbnail_has_a_bounded_texture() {
        let bytes = png(1280, 720);
        let small = Picture::decode("image/png", &bytes).unwrap();
        assert!(small.bytes() <= 312 * 200 * 4);
        assert_eq!(
            Picture::preview("image/png", &bytes).unwrap().bytes(),
            1280 * 720 * 4
        );
    }
    #[test]
    fn preview_has_twofold_cap_and_keeps_aspect() {
        let pic = Picture::decode("image/png", &png(40, 30)).unwrap();
        assert_eq!(pic.fit(800., 600., super::MAX_ZOOM), (80., 60.));
        assert_eq!(pic.fit(20., 40., super::MAX_ZOOM), (20., 15.));
    }
    #[test]
    fn rejects_spoofed_truncated_oversized_and_external_images() {
        let data = png(40, 30);
        assert!(Picture::decode("image/gif", &data).is_none());
        assert!(Picture::decode("image/png", &data[..18]).is_none());
        assert!(Picture::decode("image/png", &png(8193, 1)).is_none());
        assert!(Picture::decode("image/svg+xml", b"<svg xmlns='x'/>").is_none());
        assert!(Picture::decode("image/png", b"https://example.org/a.png").is_none());
    }
}
