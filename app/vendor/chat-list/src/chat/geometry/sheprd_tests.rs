// Modified for tedr: use the host's ink instead of the upstream theme.
use super::{Ink, highlights};
use gpui::{FontWeight, HighlightStyle, UnderlineStyle};
#[test]
fn selection_splits_styles_without_losing_emphasis_or_link_decoration() {
    let theme = Ink {
        text: 0,
        surface: 0,
        border: 0xaaaaee,
        muted: 0,
        accent: 0,
        added: 0,
        removed: 0,
    };
    let bold = HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        ..Default::default()
    };
    let underline = HighlightStyle {
        underline: Some(UnderlineStyle::default()),
        ..Default::default()
    };
    let marks = highlights(
        "éabcdef",
        vec![(0..4, bold), (4..8, underline)],
        Some(2..6),
        &theme,
    );
    assert_eq!(
        marks
            .iter()
            .map(|(range, _)| range.clone())
            .collect::<Vec<_>>(),
        vec![0..2, 2..4, 4..6, 6..8]
    );
    assert_eq!(marks[1].1.font_weight, bold.font_weight);
    assert_eq!(marks[2].1.underline, underline.underline);
    assert!(marks[0].1.background_color.is_none());
    assert!(marks[1].1.background_color.is_some());
    assert!(marks[2].1.background_color.is_some());
    assert!(marks[3].1.background_color.is_none());
}
