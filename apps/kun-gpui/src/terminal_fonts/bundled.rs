use gpui_kit::TextSystem;
use std::borrow::Cow;

pub(crate) struct BundledFont {
    pub family: &'static str,
    pub version: &'static str,
    pub license: &'static str,
    faces: &'static [&'static [u8]],
}

// Keep the exact upstream font files, copyright notices and license texts
// together in every distribution, including a standalone executable.
macro_rules! family {
    ($name:literal, $version:literal, $dir:literal, [$($file:literal),+ $(,)?]) => {
        BundledFont {
            family: $name,
            version: $version,
            license: include_str!(concat!("../../assets/fonts/", $dir, "/OFL.txt")),
            faces: &[$(include_bytes!(concat!("../../assets/fonts/", $dir, "/", $file))),+],
        }
    }
}

pub(crate) const BUNDLED: &[BundledFont] = &[
    family!(
        "JetBrains Mono",
        "2.304",
        "jetbrains-mono",
        [
            "JetBrainsMono-Regular.ttf",
            "JetBrainsMono-Bold.ttf",
            "JetBrainsMono-Italic.ttf",
            "JetBrainsMono-BoldItalic.ttf",
        ]
    ),
    family!(
        "Fira Code",
        "6.2",
        "fira-code",
        ["FiraCode-Regular.ttf", "FiraCode-Bold.ttf",]
    ),
    family!(
        "Source Code Pro",
        "2.042 / 1.062",
        "source-code-pro",
        [
            "SourceCodePro-Regular.ttf",
            "SourceCodePro-Bold.ttf",
            "SourceCodePro-It.ttf",
            "SourceCodePro-BoldIt.ttf",
        ]
    ),
    family!(
        "Maple Mono CN",
        "7.9",
        "maple-mono-cn",
        ["MapleMono-CN-Regular.ttf",]
    ),
];

pub(crate) fn is_bundled(name: &str) -> bool {
    BUNDLED
        .iter()
        .any(|font| name.eq_ignore_ascii_case(font.family))
}

pub(crate) fn register(system: &TextSystem) {
    for family in BUNDLED {
        let faces = family
            .faces
            .iter()
            .map(|bytes| Cow::Borrowed(*bytes))
            .collect();
        if let Err(error) = system.add_fonts(faces) {
            eprintln!("Could not load bundled font {}: {error}", family.family);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_family_has_a_license_and_a_matching_font_name() {
        for family in BUNDLED {
            assert!(family.license.contains("SIL OPEN FONT LICENSE Version 1.1"));
            assert!(family.license.contains("Copyright") || family.license.contains('©'));
            let name = family
                .family
                .encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>();
            assert!(!family.faces.is_empty());
            for face in family.faces {
                assert!(face.starts_with(&[0, 1, 0, 0]));
                assert!(
                    face.windows(name.len()).any(|bytes| bytes == name),
                    "{}",
                    family.family
                );
            }
        }
    }
}
