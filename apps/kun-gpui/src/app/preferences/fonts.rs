use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{
    SearchableVec, SelectDelegate, SelectEvent, SelectGroup, SelectItem, SelectState,
};
use gpui_kit::{App, AppContext, Context, Entity, SharedString, Window, div, prelude::*, px};
use kun_proto::DEFAULT_TERMINAL_FONT_FAMILY;

use crate::app::KunTerminalApp;
use crate::i18n::tr;
use crate::terminal_fonts;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FontChoice {
    Automatic,
    Family(String),
    Custom,
}

impl FontChoice {
    fn configured<'a>(&'a self, custom: &'a str) -> &'a str {
        match self {
            Self::Family(name) => name,
            Self::Custom if !custom.trim().is_empty() => custom.trim(),
            Self::Custom | Self::Automatic => DEFAULT_TERMINAL_FONT_FAMILY,
        }
    }
}

impl SelectItem for FontChoice {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::Automatic => tr("自动选择").into(),
            Self::Custom => tr("自定义字体组合").into(),
            Self::Family(name) => name.clone().into(),
        }
    }

    fn value(&self) -> &Self {
        self
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().min_w_0().truncate().child(self.title()))
            .when_some(
                match self {
                    Self::Family(name) => Some(name.clone()),
                    _ => None,
                },
                |row, family| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .font_family(family.clone())
                            .font_features(terminal_fonts::grid_features())
                            .text_sm()
                            .child(if family == "Maple Mono CN" {
                                "中文 0O 1lI"
                            } else {
                                "Aa 0O 1lI"
                            }),
                    )
                },
            )
    }
}

type Choices = SearchableVec<SelectGroup<FontChoice>>;

pub(crate) struct FontPicker {
    pub select: Entity<SelectState<Choices>>,
    pub custom: Entity<InputState>,
    available: Vec<String>,
}

fn options(families: &[String]) -> Choices {
    let mut groups =
        vec![SelectGroup::new(tr("字体方案")).items([FontChoice::Automatic, FontChoice::Custom])];
    // Only show registered faces. A locally installed copy of a bundled
    // family must not create a duplicate item or change its persisted key.
    let mut bundled = SelectGroup::new(tr("内置字体"));
    for font in terminal_fonts::BUNDLED {
        if let Some(name) = families
            .iter()
            .find(|name| name.eq_ignore_ascii_case(font.family))
        {
            bundled.items.push(FontChoice::Family(name.clone()));
        }
    }
    if !bundled.items.is_empty() {
        groups.push(bundled);
    }
    let mut system = SelectGroup::new(tr("系统等宽字体"));
    for name in families {
        if !terminal_fonts::is_bundled(name) {
            system.items.push(FontChoice::Family(name.clone()));
        }
    }
    if !system.items.is_empty() {
        groups.push(system);
    }
    SearchableVec::new(groups)
}

fn selected_index(choices: &Choices, saved: &str) -> Option<IndexPath> {
    if saved.is_empty() || saved == DEFAULT_TERMINAL_FONT_FAMILY {
        return choices.position(&FontChoice::Automatic);
    }
    // Preserve legacy lists, quoted names and unavailable fonts verbatim.
    choices
        .position(&FontChoice::Family(saved.to_owned()))
        .or_else(|| choices.position(&FontChoice::Custom))
}

impl FontPicker {
    fn new(
        available: Vec<String>,
        families: Vec<String>,
        saved: &str,
        window: &mut Window,
        cx: &mut Context<KunTerminalApp>,
    ) -> Self {
        let items = options(&families);
        let selected = selected_index(&items, saved);
        let select = cx.new(|cx| {
            cx.observe_global_in::<crate::i18n::Language>(
                window,
                move |state: &mut SelectState<Choices>, window, cx| {
                    state.set_items(options(&families), window, cx);
                },
            )
            .detach();
            SelectState::new(items, selected, window, cx).searchable(true)
        });
        cx.subscribe(&select, |app, _, _: &SelectEvent<Choices>, cx| {
            app.preferences.saved_group = None;
            cx.notify();
        })
        .detach();
        let custom = cx.new(|cx| InputState::new(window, cx).default_value(saved.to_owned()));
        crate::i18n::placeholder(&custom, "输入字体名称，用逗号分隔", window, cx);
        cx.subscribe_in(&custom, window, |app, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => app.save_preference_inputs(false, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        Self {
            select,
            custom,
            available,
        }
    }

    pub fn is_custom(&self, cx: &App) -> bool {
        matches!(
            self.select.read(cx).selected_value(),
            Some(FontChoice::Custom)
        )
    }

    pub fn value(&self, cx: &App) -> String {
        self.select
            .read(cx)
            .selected_value()
            .unwrap_or(&FontChoice::Automatic)
            .configured(&self.custom.read(cx).value())
            .to_owned()
    }

    pub fn preview_family(&self, cx: &App) -> String {
        terminal_fonts::resolve(&self.value(cx), &self.available).to_owned()
    }
}

impl KunTerminalApp {
    pub(in crate::app) fn load_terminal_fonts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.font.is_some() || self.preferences.font_scan.is_some() {
            return;
        }
        // Enumerate and measure once, only when the terminal settings are opened.
        let system = cx.text_system().clone();
        let scan = cx.background_spawn(async move {
            let available = system.all_font_names();
            let families = available
                .iter()
                .filter(|name| !name.starts_with(['.', '@']) && !name.contains(','))
                .filter(|name| {
                    terminal_fonts::is_bundled(name) || terminal_fonts::is_monospace(&system, name)
                })
                .cloned()
                .collect::<Vec<_>>();
            (available, families)
        });
        self.preferences.font_scan = Some(cx.spawn_in(window, async move |this, cx| {
            let (available, families) = scan.await;
            let _ = this.update_in(cx, |app, window, cx| {
                let saved = &app.config_info.state.settings.terminal_font_family;
                app.preferences.font =
                    Some(FontPicker::new(available, families, saved, window, cx));
                app.preferences.font_scan = None;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_defaults_and_existing_font_stacks() {
        for (saved, expected) in [
            (DEFAULT_TERMINAL_FONT_FAMILY, FontChoice::Automatic),
            ("Menlo", FontChoice::Family("Menlo".into())),
            ("Missing, Menlo", FontChoice::Custom),
            ("Not installed", FontChoice::Custom),
        ] {
            let items = options(&["Menlo".into()]);
            let item = items.item(selected_index(&items, saved).unwrap()).unwrap();
            assert_eq!(item, &expected);
            assert_eq!(item.configured(saved), saved);
        }
        let items = options(&[]);
        assert_eq!(
            items.item(selected_index(&items, "Old Font").unwrap()),
            Some(&FontChoice::Custom)
        );
    }

    #[test]
    fn bundled_families_have_stable_order_and_never_repeat_as_system_fonts() {
        let items = options(
            &[
                "Menlo",
                "Source Code Pro",
                "JetBrains Mono",
                "Maple Mono CN",
                "Fira Code",
                "JetBrains Mono",
            ]
            .map(str::to_owned),
        );
        assert_eq!(items.items_count(1), 4);
        assert_eq!(items.items_count(2), 1);
        for (row, font) in terminal_fonts::BUNDLED.iter().enumerate() {
            assert_eq!(
                selected_index(&items, font.family),
                Some(IndexPath::new(row).section(1))
            );
        }
        assert_eq!(
            selected_index(&items, "Menlo"),
            Some(IndexPath::new(0).section(2))
        );
    }

    #[test]
    fn saving_font_choices_round_trips_without_changing_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"settings":{"terminalFontSize":18,"language":"en"}}"#,
        )
        .unwrap();
        let store = kun_core::ConfigStore::at(path);
        for choice in [
            FontChoice::Family("Menlo".into()),
            FontChoice::Custom,
            FontChoice::Automatic,
        ] {
            let mut settings = store.load_readonly().state.settings;
            let value = choice.configured("First Choice, Menlo");
            settings.terminal_font_family = value.to_owned();
            store
                .save_preferences(&settings, &["terminalFontFamily"])
                .unwrap();
            let restored = store.load_readonly().state.settings;
            assert_eq!(restored.terminal_font_family, value);
            assert_eq!(restored.terminal_font_size, 18);
            assert_eq!(restored.language, "en");
        }
    }
}
