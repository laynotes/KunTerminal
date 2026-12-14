mod bundled;

use std::sync::{Arc, LazyLock};

use gpui_kit::{FontFeatures, TextSystem, font, px};

pub(crate) use bundled::{BUNDLED, is_bundled, register};

// The terminal places the cursor and selections on individual grid cells.
// Disable contextual and standard ligatures for both rendering and previews.
pub(crate) fn grid_features() -> FontFeatures {
    static FEATURES: LazyLock<FontFeatures> = LazyLock::new(|| {
        FontFeatures(Arc::new(vec![
            ("calt".into(), 0),
            ("liga".into(), 0),
            ("clig".into(), 0),
        ]))
    });
    FEATURES.clone()
}

// Used by both the preview and the terminal's grid measurement.
const FALLBACKS: &[&str] = &[
    "JetBrains Mono",
    "SF Mono",
    "Menlo",
    "Monaco",
    "Cascadia Mono",
    "Consolas",
    "DejaVu Sans Mono",
    "Courier New",
];

pub(crate) fn resolve<'a>(configured: &str, available: &'a [String]) -> &'a str {
    let lookup = |name: &str| {
        available
            .iter()
            .find(|installed| installed.eq_ignore_ascii_case(name))
            .map(String::as_str)
    };
    configured
        .split(',')
        .map(|name| name.trim().trim_matches(['\'', '"']))
        .filter(|name| !name.is_empty())
        .chain(FALLBACKS.iter().copied())
        .find_map(|name| {
            // Older configurations use the PostScript name on macOS.
            lookup(name).or_else(|| {
                if name.eq_ignore_ascii_case("SFMono-Regular") {
                    lookup("SF Mono")
                } else {
                    None
                }
            })
        })
        .unwrap_or("monospace")
}

// GPUI enumerates families, not fixed-pitch metadata. Check glyph advances
// instead of guessing from names (e.g. Menlo, Consolas, Source Code Pro).
pub(crate) fn is_monospace(system: &TextSystem, family: &str) -> bool {
    let id = system.resolve_font(&font(family.to_owned()));
    fixed_pitch(|ch| {
        system
            .advance(id, px(16.0), ch)
            .ok()
            .map(|size| f32::from(size.width))
    })
}

fn fixed_pitch(mut advance: impl FnMut(char) -> Option<f32>) -> bool {
    let Some(width) = advance('M') else {
        return false;
    };
    width > 0.0
        && ['i', 'W', '0', ' ', '.', '|']
            .into_iter()
            .all(|ch| advance(ch).is_some_and(|w| (w - width).abs() < 0.01))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_family_names_in_configuration_order() {
        let available = ["Menlo", "SF Mono", "Consolas", "JetBrains Mono"].map(String::from);
        assert_eq!(
            resolve("Missing, 'consolas', Menlo", &available),
            "Consolas"
        );
        assert_eq!(resolve("SFMono-Regular, Consolas", &available), "SF Mono");
        assert_eq!(resolve("Missing", &available), "JetBrains Mono");
        assert_eq!(resolve("Missing", &[]), "monospace");
    }

    #[test]
    fn checks_fixed_advances_and_rejects_missing_glyphs() {
        assert!(fixed_pitch(|_| Some(9.6)));
        assert!(!fixed_pitch(|ch| Some(if ch == 'i' { 4.0 } else { 9.6 })));
        assert!(!fixed_pitch(|ch| (ch != '0').then_some(9.6)));
        assert!(!fixed_pitch(|_| Some(0.0)));
    }
}
