//! Canonical image references shared by history, submission and preview.
pub fn supported(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

/// Borrow the encoded payload. Each consumer applies its own size limit before decoding.
pub fn parts(url: &str) -> Option<(&str, &str)> {
    let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    (supported(mime) && !data.is_empty()).then_some((mime, data))
}

#[test]
fn only_canonical_raster_references_are_accepted() {
    for mime in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
        let url = format!("data:{mime};base64,AA==");
        assert_eq!(parts(&url), Some((mime, "AA==")));
    }
    for url in [
        "https://example.org/a.png",
        "data:image/svg+xml;base64,AA==",
        "data:image/png;charset=utf-8;base64,AA==",
        "data:image/png;base64,",
        "data:image/png,AA==",
    ] {
        assert_eq!(parts(url), None);
    }
}
