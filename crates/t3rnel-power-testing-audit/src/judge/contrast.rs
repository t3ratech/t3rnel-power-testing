//! Whether text can be read against what is behind it, by the WCAG 2 formula.

use crate::facts::{Colour, Element, PaleText, TextStyle};
use serde::Deserialize;

/// What the screen showed around one piece of text.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Pixels {
    /// The colour most pixels have.
    pub ground: [u8; 3],
    pub share: f64,
    /// The strongest contrast any pixel has with that colour.
    pub strongest: f64,
}

/// Below the limit by less than this is a rounding question, and nobody is told about it.
const MARGIN: f64 = 0.1;

fn light(c: [f64; 3]) -> f64 {
    let part = |v: f64| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(c[0]) + 0.7152 * part(c[1]) + 0.0722 * part(c[2])
}

pub fn ratio(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn over(top: Colour, under: [f64; 3]) -> [f64; 3] {
    let a = top[3].clamp(0.0, 1.0);
    [0, 1, 2].map(|i| top[i] * a + under[i] * (1.0 - a))
}

fn rounded(c: [f64; 3]) -> [u8; 3] {
    c.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

fn exact(c: [u8; 3]) -> [f64; 3] {
    c.map(f64::from)
}

/// 3:1 for large text (24 px, or 18.66 px when bold), 4.5:1 for the rest.
fn needed(px: f64, bold: bool) -> f64 {
    if px >= 24.0 || (bold && px >= 18.66) {
        3.0
    } else {
        4.5
    }
}

fn weak(style: &TextStyle) -> Option<PaleText> {
    // The page itself is white where nothing paints it.
    let ground = style.layers.iter().rev().fold([255.0; 3], |under, layer| over(*layer, under));
    let ink = over(style.ink, ground);
    let ratio = ratio(ink, ground);
    let needed = needed(style.px, style.bold);
    // Text in the colour of its background is hidden on purpose, whatever the purpose is.
    if ratio >= needed - MARGIN || ratio < 1.05 || style.ink[3] < 0.1 {
        return None;
    }
    Some(PaleText {
        about: Element::default(),
        ink: rounded(ink),
        ground: rounded(ground),
        ratio,
        needed,
        px: style.px,
        bold: style.bold,
    })
}

/// The text styles that look too pale, the worst first, with elements to check on the screen.
pub fn candidates(styles: &[TextStyle]) -> Vec<(PaleText, &[Element])> {
    let mut found: Vec<_> = styles.iter().filter_map(|s| weak(s).map(|p| (p, s.samples.as_slice()))).collect();
    found.sort_by(|a, b| (a.0.ratio / a.0.needed).total_cmp(&(b.0.ratio / b.0.needed)));
    found
}

/// The pixels must show the background we computed, and nothing that stands out more than the text should.
pub fn agrees(pale: &PaleText, pixels: &Pixels) -> bool {
    let same = pale.ground.iter().zip(pixels.ground).all(|(a, b)| a.abs_diff(b) <= 5);
    same && pixels.share >= 0.25 && pixels.strongest > 1.04 && pixels.strongest <= pale.ratio * 1.1 + 0.15
}

/// The nearest colour with enough contrast: the same colour, made darker or lighter step by step.
pub fn repaired(ink: [u8; 3], ground: [u8; 3], needed: f64) -> [u8; 3] {
    let ground = exact(ground);
    let try_towards = |end: f64| {
        (1..=100).map(|i| f64::from(i) / 100.0).find_map(|t| {
            let c = rounded(exact(ink).map(|v| v + (end - v) * t));
            (ratio(exact(c), ground) >= needed + 0.05).then_some((t, c))
        })
    };
    match (try_towards(0.0), try_towards(255.0)) {
        (Some(dark), Some(pale)) => if dark.0 <= pale.0 { dark.1 } else { pale.1 },
        (Some(one), None) | (None, Some(one)) => one.1,
        (None, None) => if light(ground) > 0.18 { [0; 3] } else { [255; 3] },
    }
}

pub fn ratio_of(a: [u8; 3], b: [u8; 3]) -> f64 {
    ratio(exact(a), exact(b))
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(ink: Colour, layers: &[Colour], px: f64, bold: bool) -> TextStyle {
        TextStyle { ink, layers: layers.to_vec(), px, bold, count: 1, samples: vec![] }
    }

    #[test]
    fn the_formula_gives_the_known_values() {
        assert!((ratio([0.0; 3], [255.0; 3]) - 21.0).abs() < 1e-9);
        assert!((ratio_of([0x76; 3], [255; 3]) - 4.54).abs() < 0.01);
        assert!((ratio_of([0x99; 3], [255; 3]) - 2.85).abs() < 0.01);
    }

    #[test]
    fn grey_on_white_is_too_pale_and_near_misses_are_left_alone() {
        let p = weak(&style([170.0, 170.0, 170.0, 1.0], &[], 16.0, false)).unwrap();
        assert_eq!((p.needed, p.ground), (4.5, [255; 3]));
        assert!(weak(&style([0x77 as f64, 0x77 as f64, 0x77 as f64, 1.0], &[], 16.0, false)).is_none(), "4.48:1 is a rounding question");
        assert!(weak(&style([0x90 as f64, 0x90 as f64, 0x90 as f64, 1.0], &[], 24.0, false)).is_none(), "large text needs 3:1");
        assert!(weak(&style([255.0, 255.0, 255.0, 1.0], &[], 16.0, false)).is_none(), "hidden on purpose");
    }

    #[test]
    fn see_through_colours_are_mixed_with_what_is_behind_them() {
        // Black at 40% on a half black layer over white.
        let p = weak(&style([0.0, 0.0, 0.0, 0.4], &[[0.0, 0.0, 0.0, 0.5]], 16.0, false)).unwrap();
        assert_eq!((p.ground, p.ink), ([128; 3], [77; 3]));
        let dark = weak(&style([90.0, 90.0, 90.0, 1.0], &[[20.0, 20.0, 20.0, 1.0]], 16.0, false)).unwrap();
        assert_eq!(dark.ground, [20; 3]);
    }

    #[test]
    fn the_screen_has_the_last_word() {
        let p = weak(&style([170.0, 170.0, 170.0, 1.0], &[], 16.0, false)).unwrap();
        let seen = |ground, share, strongest| agrees(&p, &Pixels { ground, share, strongest });
        assert!(seen([255; 3], 0.8, 2.2));
        assert!(!seen([10, 20, 30], 0.8, 2.2), "it stands on something else, a picture for example");
        assert!(!seen([255; 3], 0.8, 9.0), "something there is much darker than the text should be");
        assert!(!seen([255; 3], 0.8, 1.0), "nothing is drawn there");
    }

    #[test]
    fn the_repaired_colour_passes_and_goes_the_shorter_way() {
        for (ink, ground, needed) in [([170; 3], [255; 3], 4.5), ([90; 3], [20; 3], 4.5), ([200, 30, 30], [120, 20, 20], 3.0)] {
            let c = repaired(ink, ground, needed);
            assert!(ratio_of(c, ground) >= needed, "{c:?}");
        }
        assert!(repaired([170; 3], [255; 3], 4.5)[0] < 170 && repaired([90; 3], [20; 3], 4.5)[0] > 90);
        assert_eq!(hex([1, 171, 255]), "#01abff");
    }
}
