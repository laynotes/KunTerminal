use gpui_kit::Context;

use super::KunTerminalApp;
use crate::theme::ThemeMode;

const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const WEBSITE_BASE_URL: &str = "https://laynotes.github.io/KunTerminal/";
pub(crate) const GUIDE_BASE_URL: &str = "https://laynotes.github.io/KunTerminal/guide/";

pub(crate) fn website_url(english: bool, dark: bool) -> String {
    let lang = if english { "en" } else { "zh" };
    let theme = if dark { "dark" } else { "light" };
    format!("{WEBSITE_BASE_URL}?lang={lang}&theme={theme}")
}

pub(crate) fn interactive_guide_url(english: bool, dark: bool) -> String {
    let lang = if english { "en" } else { "zh" };
    let theme = if dark { "dark" } else { "light" };
    format!("{GUIDE_BASE_URL}?from=app&v={VERSION}&lang={lang}&theme={theme}")
}

impl KunTerminalApp {
    pub(crate) fn open_interactive_guide(&mut self, cx: &mut Context<Self>) {
        let url = interactive_guide_url(
            crate::i18n::english(),
            self.active_skin.mode() == ThemeMode::Dark,
        );
        cx.open_url(&url);
    }

    pub(crate) fn open_website(&mut self, cx: &mut Context<Self>) {
        let url = website_url(
            crate::i18n::english(),
            self.active_skin.mode() == ThemeMode::Dark,
        );
        cx.open_url(&url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn website_url_formats_language_and_theme() {
        assert_eq!(
            website_url(false, false),
            "https://laynotes.github.io/KunTerminal/?lang=zh&theme=light"
        );
        assert_eq!(
            website_url(true, true),
            "https://laynotes.github.io/KunTerminal/?lang=en&theme=dark"
        );
    }

    #[test]
    fn interactive_guide_url_formats_app_version_language_and_theme() {
        assert_eq!(
            interactive_guide_url(false, false),
            format!("https://laynotes.github.io/KunTerminal/guide/?from=app&v={VERSION}&lang=zh&theme=light")
        );
        assert_eq!(
            interactive_guide_url(true, true),
            format!("https://laynotes.github.io/KunTerminal/guide/?from=app&v={VERSION}&lang=en&theme=dark")
        );
    }
}
