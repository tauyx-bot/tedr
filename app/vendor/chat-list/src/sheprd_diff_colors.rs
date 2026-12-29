// Sheprd c0c291e3, Copyright 2026 Fabien Penso, Apache-2.0.
// contrast.rs, config/theme.rs, chat/view/rich/code.rs: tedr supplies theme hues.
use crate::{Ink as Theme, diff::Kind as DiffKind};
use std::{cell::RefCell, collections::HashMap};
fn channels(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 255) as f32 / 255.)
}

fn pack(rgb: [f32; 3]) -> u32 {
    rgb.iter().fold(0, |packed, channel| {
        (packed << 8) | (channel.clamp(0., 1.) * 255.).round() as u32
    })
}

fn to_linear(channel: f32) -> f32 {
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(channel: f32) -> f32 {
    if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1. / 2.4) - 0.055
    }
}

/// WCAG relative luminance.
pub(crate) fn luminance(color: u32) -> f32 {
    let [r, g, b] = channels(color).map(to_linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG contrast ratio, from 1 (identical) to 21 (black on white).
pub(crate) fn ratio(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn worst(color: u32, backgrounds: &[u32]) -> f32 {
    backgrounds
        .iter()
        .map(|&background| ratio(color, background))
        .fold(f32::INFINITY, f32::min)
}

fn to_oklab(color: u32) -> [f32; 3] {
    let [r, g, b] = channels(color).map(to_linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Linear sRGB channels, outside 0 to 1 when the color is out of gamut.
fn linear_from_oklab([lightness, a, b]: [f32; 3]) -> [f32; 3] {
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

/// What rounding to 8 bits hides, so a color on the gamut's edge counts as in.
const GAMUT_SLACK: f32 = 1e-4;

fn in_gamut(color: [f32; 3]) -> bool {
    linear_from_oklab(color)
        .iter()
        .all(|channel| (-GAMUT_SLACK..=1. + GAMUT_SLACK).contains(channel))
}

/// Remaining rounding error is clipped per channel; the caller measures the
/// packed color it gets back.
fn from_oklab(color: [f32; 3]) -> u32 {
    pack(linear_from_oklab(color).map(|channel| from_linear(channel.clamp(0., 1.))))
}

/// `color` with its chroma reduced just enough to fit sRGB, keeping its
/// lightness and hue. Clipping channels instead keeps a lifted saturated red
/// at the gamut's pure red, darker than the lightness asked for, so no step
/// of [`ink`]'s search would pass until white.
fn fit_gamut(color @ [lightness, a, b]: [f32; 3]) -> [f32; 3] {
    if in_gamut(color) {
        return color;
    }
    let (mut inside, mut outside) = (0., 1.);
    for _ in 0..STEPS {
        let middle = (inside + outside) / 2.;
        if in_gamut([lightness, a * middle, b * middle]) {
            inside = middle;
        } else {
            outside = middle;
        }
    }
    [lightness, a * inside, b * inside]
}

/// Pastels moved far from their lightness turn to mud unless they gain some
/// colorfulness on the way, so chroma grows with the distance travelled.
const CHROMA_GAIN: f32 = 1.5;

/// Bisection steps over OKLab lightness; well below one 8-bit step.
const STEPS: usize = 16;

/// `color` with its OKLCH lightness moved just far enough to reach `target`
/// against every one of `backgrounds`, keeping its hue. A color that already
/// passes comes back unchanged, so a theme that reads well is left alone.
/// Moves toward black on light chrome and toward white on dark chrome; a
/// target the chrome cannot allow ends at that pole.
pub(crate) fn ink(color: u32, backgrounds: &[u32], target: f32) -> u32 {
    if worst(color, backgrounds) >= target {
        return color;
    }
    let darken = worst(0x000000, backgrounds) >= worst(0xffffff, backgrounds);
    let pole = if darken { 0x000000 } else { 0xffffff };
    let [lightness, a, b] = to_oklab(color);
    let span = if darken { lightness } else { 1. - lightness };
    if span <= f32::EPSILON {
        return pole;
    }
    // `near` fails and `far` passes: close in on the least movement that passes.
    let (mut near, mut far) = (lightness, if darken { 0. } else { 1. });
    let mut found = pole;
    for _ in 0..STEPS {
        let middle = (near + far) / 2.;
        let gain = 1. + CHROMA_GAIN * (middle - lightness).abs() / span;
        let candidate = from_oklab(fit_gamut([middle, a * gain, b * gain]));
        if worst(candidate, backgrounds) >= target {
            found = candidate;
            far = middle;
        } else {
            near = middle;
        }
    }
    found
}
/// Distinct inputs kept before the cache starts over. A theme inks a few
/// dozen fixed colors, so this is only reached after many theme switches.
const CACHE_LIMIT: usize = 512;

type CacheKey = (u32, [u32; 3], u32);

thread_local! {
    static CACHE: RefCell<HashMap<CacheKey, u32>> = RefCell::new(HashMap::new());
}

/// [`ink`] against a theme's three chrome backgrounds, remembered per thread:
/// render calls it for every dot and badge on every frame, and a color that
/// has to move costs a bisection.
pub(crate) fn ink_on_chrome(color: u32, chrome: [u32; 3], target: f32) -> u32 {
    let key = (color, chrome, target.to_bits());
    CACHE.with(|cache| {
        if let Some(&inked) = cache.borrow().get(&key) {
            return inked;
        }
        let inked = ink(color, &chrome, target);
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, inked);
        inked
    })
}
pub(crate) fn mix(base: u32, over: u32, percent: u32) -> u32 {
    let channel = |shift: u32| {
        let base = (base >> shift) & 255;
        let over = (over >> shift) & 255;
        (base * (100 - percent) + over * percent) / 100
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn text_ink(color: u32, background: u32) -> u32 {
    ink_on_chrome(color, [background; 3], 4.5)
}
const DIFF_TINT: u32 = 17;
/// A row's fill and ink: tinted for a changed line, muted for a patch's
/// own headers, and the block's own otherwise.
pub(crate) fn diff_colors(theme: &Theme, kind: Option<DiffKind>) -> (u32, u32) {
    let background = match kind {
        Some(DiffKind::Added) => mix(theme.surface, theme.added, DIFF_TINT),
        Some(DiffKind::Removed) => mix(theme.surface, theme.removed, DIFF_TINT),
        _ => theme.surface,
    };
    let ink = if kind == Some(DiffKind::Meta) {
        theme.muted
    } else {
        theme.text
    };
    (background, text_ink(ink, background))
}

/// The ink of a changed line's leading sign, so the change does not rest on
/// its row's tint alone.
pub(crate) fn diff_sign(theme: &Theme, kind: Option<DiffKind>, background: u32) -> Option<u32> {
    let color = match kind? {
        DiffKind::Added => theme.added,
        DiffKind::Removed => theme.removed,
        DiffKind::Context | DiffKind::Meta => return None,
    };
    Some(text_ink(color, background))
}

#[test]
fn patch_ink_and_signs_contrast_with_their_rows() {
    assert!(crate::diff::is_diff("PATCH") && crate::diff::is_diff("diff"));
    assert!(!crate::diff::is_diff("rust"));
    for surface in [0xf8f9fa, 0x202020] {
        let theme = Theme {
            surface,
            text: 0x777777,
            muted: 0x999999,
            added: 0x22bb66,
            removed: 0xc93a3a,
            accent: 0,
            border: 0,
        };
        for row in crate::diff::rows("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new", 5) {
            let (fill, ink) = diff_colors(&theme, Some(row.kind));
            assert!(ratio(ink, fill) >= 4.5);
            let sign = diff_sign(&theme, Some(row.kind), fill);
            assert_eq!(
                sign.is_some(),
                matches!(row.kind, DiffKind::Added | DiffKind::Removed)
            );
            assert_eq!(sign.is_some(), fill != surface);
            if let Some(color) = sign {
                assert!(ratio(color, fill) >= 4.5);
            }
        }
    }
}
