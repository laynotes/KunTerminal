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
        let initial = if select.read(cx).selected_value() == Some(&FontChoice::Custom) {
            saved.to_owned()
        } else {
            String::new()
        };
        let custom = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        crate::i18n::placeholder(&custom, "输入字体名称，用逗号分隔", window, cx);
        cx.subscribe_in(
            &select,
            window,
            |app, _, event: &SelectEvent<Choices>, window, cx| {
                let SelectEvent::Confirm(Some(choice)) = event else {
                    return;
                };
                // Start the first custom edit with the currently applied family,
                // even if the user changed it after opening Settings.
                if *choice == FontChoice::Custom
                    && let Some(font) = &app.preferences.font
                    && font.custom.read(cx).value().is_empty()
                {
                    let saved = app.config_info.state.settings.terminal_font_family.clone();
                    font.custom
                        .update(cx, |field, cx| field.set_value(saved, window, cx));
                }
                app.save_font_choice(window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&custom, window, |app, _, event, window, cx| {
            if !app
                .preferences
                .font
                .as_ref()
                .is_some_and(|font| font.is_custom(cx))
            {
                return;
            }
            match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    app.save_font_choice(window, cx)
                }
                InputEvent::Change => {
                    app.preferences.font_autosave = Some(super::delayed_save(
                        window,
                        cx,
                        KunTerminalApp::save_font_choice,
                    ));
                    cx.notify();
                }
                _ => {}
            }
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
    fn save_font_choice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.font_autosave = None;
        let Some(font) = &self.preferences.font else {
            return;
        };
        let value = font.value(cx);
        cx.notify();
        if value == self.config_info.state.settings.terminal_font_family {
            return;
        }
        let mut settings = self.config_info.state.settings.clone();
        settings.terminal_font_family = value;
        if !self.save_preferences(settings, &["terminalFontFamily"], cx)
            && let Some(font) = &self.preferences.font
            && !font.is_custom(cx)
        {
            // Failed preset changes must not appear applied. Keep custom text
            // editable so the user can retry by pressing Enter.
            let saved = &self.config_info.state.settings.terminal_font_family;
            let choice = if saved == DEFAULT_TERMINAL_FONT_FAMILY {
                FontChoice::Automatic
            } else {
                FontChoice::Family(saved.clone())
            };
            font.select.update(cx, |state, cx| {
                state.set_selected_value(&choice, window, cx);
                if state.selected_value().is_none() {
                    state.set_selected_value(&FontChoice::Custom, window, cx);
                }
            });
        }
    }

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
    use super::super::tests::preferences_window;
    use super::*;
    use crate::views::settings::SettingsTab;
    use gpui_kit::{TestAppContext, VisualTestContext, test::TestWindowExt};
    use kun_core::ConfigStore;

    fn font_window<'a>(
        cx: &'a mut TestAppContext,
        store: &ConfigStore,
    ) -> (Entity<KunTerminalApp>, &'a mut VisualTestContext) {
        let (app, cx) = preferences_window(cx, store);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.settings_tab = SettingsTab::Terminal;
                let families = vec!["Menlo".to_string(), "Monaco".to_string()];
                app.preferences.font = Some(FontPicker::new(
                    families.clone(),
                    families,
                    &app.config_info.state.settings.terminal_font_family,
                    window,
                    cx,
                ));
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("save-preferences").is_none());
        });
        (app, cx)
    }

    fn confirm(app: &Entity<KunTerminalApp>, choice: FontChoice, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let select = app
                .read(cx)
                .preferences
                .font
                .as_ref()
                .unwrap()
                .select
                .clone();
            select.update(cx, |state, cx| {
                state.set_selected_value(&choice, window, cx);
                cx.emit(SelectEvent::<Choices>::Confirm(Some(choice)));
            });
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn font_confirmation_saves_but_search_and_cancel_do_not(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::at(path.clone());
        let (app, cx) = font_window(cx, &store);
        cx.update(|window, cx| {
            window.click("input", cx);
            window.input("Menlo", cx);
            window.press("escape", cx);
        });
        cx.run_until_parked();
        assert!(!path.exists());
        cx.update(|window, cx| {
            window.click("input", cx);
            window.input("Menlo", cx);
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.update(|window, cx| window.press("enter", cx));
        cx.run_until_parked();
        assert_eq!(
            store.load_readonly().state.settings.terminal_font_family,
            "Menlo"
        );
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).config_info.state.settings.terminal_font_family,
                "Menlo"
            );
        });
        confirm(&app, FontChoice::Automatic, cx);
        assert_eq!(
            store.load_readonly().state.settings.terminal_font_family,
            DEFAULT_TERMINAL_FONT_FAMILY
        );
    }

    #[gpui_kit::test]
    fn custom_font_autosave_respects_later_selections(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("config.json"));
        let (app, cx) = font_window(cx, &store);
        confirm(&app, FontChoice::Family("Monaco".into()), cx);
        confirm(&app, FontChoice::Custom, cx);
        let custom = cx.update(|window, cx| {
            let custom = app
                .read(cx)
                .preferences
                .font
                .as_ref()
                .unwrap()
                .custom
                .clone();
            assert_eq!(custom.read(cx).value(), "Monaco");
            custom.update(cx, |input, cx| {
                input.replace_all("Custom, Menlo", window, cx)
            });
            custom
        });
        let saved = || store.load_readonly().state.settings.terminal_font_family;
        assert_eq!(saved(), "Monaco");
        cx.executor().advance_clock(super::super::AUTOSAVE_DELAY);
        assert_eq!(saved(), "Custom, Menlo");
        cx.update(|window, cx| {
            custom.update(cx, |input, cx| {
                input.replace_all("Other, Monaco", window, cx);
                cx.emit(InputEvent::Blur);
            });
        });
        assert_eq!(saved(), "Other, Monaco");
        cx.update(|window, cx| {
            custom.update(cx, |input, cx| input.replace_all("pending", window, cx));
        });
        confirm(&app, FontChoice::Family("Menlo".into()), cx);
        cx.executor().advance_clock(super::super::AUTOSAVE_DELAY);
        assert_eq!(saved(), "Menlo");
    }

    #[gpui_kit::test]
    fn failed_font_selection_restores_saved_choice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = ConfigStore::at(path.clone());
        let (app, cx) = font_window(cx, &store);
        confirm(&app, FontChoice::Family("Monaco".into()), cx);
        std::fs::write(&path, "invalid").unwrap();
        confirm(&app, FontChoice::Family("Menlo".into()), cx);
        cx.update(|_, cx| {
            let prefs = &app.read(cx).preferences;
            assert!(prefs.error.is_some());
            assert_eq!(prefs.font.as_ref().unwrap().value(cx), "Monaco");
        });
        assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid");
    }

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
