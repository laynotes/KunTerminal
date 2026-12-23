//! Alias tab of the Quick Commands panel: list, editor, validation and the
//! "apply to current session" action.
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable, WindowExt};
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div, prelude::*, px,
};
use kun_proto::{
    ALIAS_SHELLS, CommandAlias, ResourceScope, alias_injection, shell_label, shell_supported,
    validate_command_aliases,
};
use uuid::Uuid;

use super::{CommandContext, CommandItem, PanelTab, PendingDelete, render_delete_confirm};
use crate::i18n::tr;
use crate::persistence::auto_apply_aliases;
use crate::terminal_view::TerminalSessionStatus;
use crate::terminal_workspace::TerminalWorkspace;
use crate::theme::KunTheme;
use crate::views::controls::{
    action_button, compact_button, micro_button, notice_notification, small_icon_button,
    toggle_button, warning_notification,
};

const MANUAL_HINT: &str = "自动应用已关闭。可手动应用到当前会话，或在「快捷操作」中开启自动应用。";

pub(in crate::terminal_workspace) struct AliasDraft {
    id: String,
    pub(super) name: Entity<InputState>,
    expansion: Entity<InputState>,
    description: Entity<InputState>,
    shells: Vec<String>,
    scope: ResourceScope,
    connection_id: String,
    server_group: String,
    enabled: bool,
    from_history: bool,
}

impl AliasDraft {
    fn new(source: CommandAlias, from_history: bool, window: &mut Window, cx: &mut App) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(source.name));
        crate::i18n::placeholder(&name, "别名，例如 ll", window, cx);
        let expansion = cx.new(|cx| InputState::new(window, cx).default_value(source.expansion));
        crate::i18n::placeholder(&expansion, "展开为，例如 ls -l", window, cx);
        let description =
            cx.new(|cx| InputState::new(window, cx).default_value(source.description));
        crate::i18n::placeholder(&description, "说明（可选）", window, cx);
        Self {
            id: source.id,
            name,
            expansion,
            description,
            shells: source.shells,
            scope: source.scope,
            connection_id: source.connection_id,
            server_group: source.server_group,
            enabled: source.enabled,
            from_history,
        }
    }

    fn read(&self, cx: &App) -> CommandAlias {
        CommandAlias {
            id: self.id.clone(),
            name: self.name.read(cx).value().trim().to_owned(),
            expansion: self.expansion.read(cx).value().to_string(),
            description: self.description.read(cx).value().trim().to_owned(),
            shells: ALIAS_SHELLS
                .iter()
                .filter(|shell| self.shells.iter().any(|item| item == *shell))
                .map(|shell| (*shell).to_owned())
                .collect(),
            scope: self.scope,
            connection_id: if self.scope == ResourceScope::Private {
                self.connection_id.trim().to_owned()
            } else {
                String::new()
            },
            server_group: if self.scope == ResourceScope::Group {
                self.server_group.trim().to_owned()
            } else {
                String::new()
            },
            enabled: self.enabled,
        }
    }
}

fn panel_tab_button(
    id: &'static str,
    label: String,
    selected: bool,
    theme: &KunTheme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover_text = theme.text;
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.clone())
        .h_full()
        .px(px(2.0))
        .flex()
        .items_center()
        .justify_center()
        .border_b_2()
        .border_color(if selected {
            theme.primary
        } else {
            gpui_kit::transparent_black()
        })
        .text_xs()
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if selected {
            theme.accent_text()
        } else {
            theme.secondary_text()
        })
        .cursor_pointer()
        .hover(move |style| style.text_color(hover_text))
        .child(label)
        .on_click(on_click)
}

/// Whether an alias applies to the shell family of the focused terminal.
/// An empty family (no terminal or unsupported shell) shows every alias.
fn alias_applies_to(alias: &CommandAlias, family: &str) -> bool {
    family.is_empty() || alias.shells.iter().any(|shell| shell == family)
}

fn alias_applies_to_context(alias: &CommandAlias, ctx: &CommandContext) -> bool {
    alias.matches_context(ctx.connection_id.as_deref(), ctx.server_group.as_deref())
        && alias_applies_to(alias, &ctx.shell_family)
}

fn alias_matches_query(alias: &CommandAlias, query: &str) -> bool {
    query.is_empty()
        || [&alias.name, &alias.expansion, &alias.description, &alias.server_group]
            .iter()
            .any(|s| s.to_lowercase().contains(query))
}

fn upsert_alias(aliases: &mut Vec<CommandAlias>, alias: CommandAlias) {
    if let Some(existing) = aliases
        .iter_mut()
        .find(|a| !alias.id.is_empty() && a.id == alias.id)
    {
        *existing = alias;
    } else {
        aliases.push(alias);
    }
}

fn enabled_definitions(aliases: &[CommandAlias], family: &str) -> Vec<(String, String)> {
    let mut seen: Vec<String> = Vec::new();
    aliases
        .iter()
        .filter(|a| a.enabled && alias_applies_to(a, family))
        .filter_map(|a| {
            let key = a.name.trim().to_ascii_lowercase();
            if seen.contains(&key) {
                None
            } else {
                seen.push(key);
                Some((a.name.clone(), a.expansion.clone()))
            }
        })
        .collect()
}

fn hidden_aliases_hint(count: usize) -> String {
    if crate::i18n::english() {
        format!(
            "{count} alias{} for other scopes/shells hidden",
            if count == 1 { "" } else { "es" }
        )
    } else {
        format!("已隐藏其他范围/终端的 {count} 个别名")
    }
}

impl TerminalWorkspace {
    fn focused_shell_family(&self, cx: &App) -> String {
        self.focused_pane_entity()
            .map(|pane| pane.read(cx).shell_family().to_owned())
            .unwrap_or_default()
    }

    fn matching_alias_sessions(&self, alias: &CommandAlias, cx: &App) -> usize {
        self.panes
            .values()
            .filter(|pane| {
                let view = pane.read(cx);
                let (conn_id, _, group) = self.pane_scope(view, cx);
                view.status == TerminalSessionStatus::Active
                    && shell_supported(view.shell_family())
                    && alias.matches_context(conn_id.as_deref(), group.as_deref())
                    && alias_applies_to(alias, view.shell_family())
            })
            .count()
    }

    /// Count enabled and total aliases for the selected scope & shell filter.
    pub(super) fn alias_counts(&self, cx: &App) -> (usize, usize) {
        let ctx = self.command_context(cx);
        let mut total = 0usize;
        let mut enabled = 0usize;
        for alias in &self.command_panel.state.aliases {
            if self.command_panel.show_all_aliases || alias_applies_to_context(alias, &ctx) {
                total += 1;
                if alias.enabled {
                    enabled += 1;
                }
            }
        }
        (total, enabled)
    }

    pub(crate) fn new_alias_from_history(
        &mut self,
        command: String,
        source_shell: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_panel.has_draft() {
            self.set_drawer(Some(super::super::Drawer::Commands), window, cx);
            window.push_notification(warning_notification(tr("请先完成或取消当前编辑。"), cx), cx);
            return;
        }
        if command.chars().any(char::is_control) {
            window.push_notification(
                warning_notification(tr("多行或含控制字符的命令不能保存为别名"), cx),
                cx,
            );
            return;
        }
        let alias = CommandAlias {
            expansion: command,
            shells: source_shell
                .filter(|s| shell_supported(s))
                .into_iter()
                .collect(),
            enabled: false,
            ..Default::default()
        };
        self.begin_alias_draft(alias, true, window, cx);
    }

    pub(super) fn open_alias_draft(
        &mut self,
        existing: Option<CommandAlias>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let alias = existing.unwrap_or_else(|| {
            let mut alias = CommandAlias::default();
            let family = self.focused_shell_family(cx);
            if shell_supported(&family) {
                alias.shells = vec![family];
            }
            alias
        });
        self.begin_alias_draft(alias, false, window, cx);
    }

    fn begin_alias_draft(
        &mut self,
        alias: CommandAlias,
        from_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_drawer(Some(super::super::Drawer::Commands), window, cx);
        let draft = AliasDraft::new(alias, from_history, window, cx);
        for input in [&draft.name, &draft.expansion, &draft.description] {
            cx.subscribe_in(
                input,
                window,
                |workspace, _, event, window, cx| match event {
                    InputEvent::Change => {
                        workspace.command_panel.error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        workspace.save_alias_draft(window, cx);
                    }
                    _ => {}
                },
            )
            .detach();
        }
        self.command_panel.alias_draft = Some(draft);
        self.command_panel.tab = PanelTab::Aliases;
        self.command_panel.pending_delete = None;
        self.command_panel.draft = None;
        self.command_panel.error = None;
        if let Some(draft) = &self.command_panel.alias_draft {
            cx.focus_view(&draft.name, window);
        }
        cx.notify();
    }

    fn save_alias_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.command_panel.alias_draft.as_ref() else {
            return;
        };
        let mut alias = draft.read(cx);
        if alias.id.is_empty() {
            alias.id = Uuid::new_v4().to_string();
        }
        if let Err(message) = self.validate_alias_draft(&alias) {
            self.command_panel.error = Some(crate::feedback::FormError::Validation(message));
            cx.notify();
            return;
        }
        let id = alias.id.clone();
        if self.change_aliases(move |aliases| upsert_alias(aliases, alias), cx) {
            self.command_panel.alias_draft = None;
            let ctx = self.command_context(cx);
            let panel = &mut self.command_panel;
            if let Some(saved) = panel.state.aliases.iter().find(|item| item.id == id) {
                panel.show_all_aliases |= !alias_applies_to_context(saved, &ctx);
                let query = panel.search.read(cx).value().trim().to_lowercase();
                if !alias_matches_query(saved, &query) {
                    panel
                        .search
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                panel.scroll.request(format!("alias-item-{id}"));
            }
            self.focus_command_search(window, cx);
            cx.notify();
        }
    }

    fn validate_alias_draft(&self, alias: &CommandAlias) -> Result<(), String> {
        let mut prospective = self.command_panel.state.aliases.clone();
        upsert_alias(&mut prospective, alias.clone());
        validate_command_aliases(&prospective)
    }

    fn set_alias_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.command_panel.error = None;
        self.change_aliases(
            move |aliases| {
                if let Some(alias) = aliases.iter_mut().find(|item| item.id == id) {
                    alias.enabled = enabled;
                }
            },
            cx,
        );
    }

    // Compare against the same on-disk snapshot we edit. Saving an inactive
    // alias or changing a description should not write anything to a PTY.
    fn change_aliases(
        &mut self,
        edit: impl FnOnce(&mut Vec<CommandAlias>),
        cx: &mut Context<Self>,
    ) -> bool {
        let automatic = auto_apply_aliases(cx);
        let mut before = Vec::new();
        if !self.change_commands(
            |state| {
                if automatic {
                    before = state.aliases.clone();
                }
                edit(&mut state.aliases);
            },
            cx,
        ) {
            return false;
        }
        let after = self.command_panel.state.aliases.clone();
        // Future switches need the latest definitions even if auto-apply was
        // off during the edit. Keep live writes scoped to matching panes.
        let pane_updates: Vec<_> = self
            .panes
            .values()
            .map(|pane| {
                let view = pane.read(cx);
                let before_eff = self.effective_aliases_for_pane(&before, view, cx);
                let after_eff = self.effective_aliases_for_pane(&after, view, cx);
                (pane.clone(), before_eff, after_eff)
            })
            .collect();
        for (pane, before_eff, after_eff) in pane_updates {
            pane.update(cx, |view, cx| {
                let family = view.shell_family();
                if automatic
                    && enabled_definitions(&before_eff, family)
                        != enabled_definitions(&after_eff, family)
                {
                    view.sync_aliases(&after_eff, cx);
                } else {
                    view.set_alias_definitions(&after_eff);
                }
            });
        }
        if let Ok(Some(terminal)) = self.app.read_with(cx, |app, _| app.ide_terminal()) {
            let ide_aliases = self.effective_aliases_for_pane(&after, terminal.read(cx), cx);
            terminal.update(cx, |view, _| view.set_alias_definitions(&ide_aliases));
        }
        true
    }

    fn duplicate_alias(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self
            .command_panel
            .state
            .aliases
            .iter()
            .find(|alias| alias.id == id)
            .cloned()
        else {
            return;
        };
        let mut copy = source.clone();
        copy.id = Uuid::new_v4().to_string();
        // Disabled copies do not reserve a name, so the user can rename it and
        // enable it without a duplicate-alias conflict.
        copy.enabled = false;
        let saved = copy.id.clone();
        if self.change_aliases(move |aliases| aliases.push(copy), cx) {
            self.command_panel
                .scroll
                .request(format!("alias-item-{saved}"));
            window.push_notification(
                notice_notification(
                    crate::i18n::Message::Named("已复制别名", source.name).text(),
                    cx,
                )
                .id::<CommandItem>(),
                cx,
            );
        }
    }

    fn delete_alias(
        &mut self,
        alias_id: &str,
        alias_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = alias_id.to_owned();
        if self.change_aliases(move |aliases| aliases.retain(|alias| alias.id != id), cx) {
            self.command_panel.pending_delete = None;
            self.command_panel.alias_draft = None;
            window.push_notification(
                notice_notification(
                    crate::i18n::Message::Named("已删除别名", alias_name.to_owned()).text(),
                    cx,
                )
                .id::<CommandItem>(),
                cx,
            );
        }
    }

    fn can_apply_aliases(&self, cx: &App) -> bool {
        self.focused_pane_entity().is_some_and(|pane| {
            let view = pane.read(cx);
            let effective =
                self.effective_aliases_for_pane(self.command_panel.aliases(), view, cx);
            view.alias_ready().is_ok() && view.alias_script(&effective).is_some()
        })
    }

    fn apply_aliases_to_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.focused_pane_entity() else {
            window.push_notification(warning_notification(tr("请先回到空闲的命令提示符"), cx), cx);
            return;
        };
        let effective = {
            let view = pane.read(cx);
            self.effective_aliases_for_pane(self.command_panel.aliases(), view, cx)
        };
        let result = pane.update(cx, |view, cx| {
            let script = view
                .alias_script(&effective)
                .ok_or("当前 Shell 没有可用的命令别名")?;
            view.apply_alias_script(script, cx)
        });
        if let Err(reason) = result {
            window.push_notification(warning_notification(tr(reason), cx), cx);
        }
    }

    pub(super) fn render_command_tabs(
        &self,
        total_commands: usize,
        alias_total: usize,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.command_panel.tab;
        let commands_label = if crate::i18n::english() {
            format!("Commands ({total_commands})")
        } else {
            format!("快捷命令 ({total_commands})")
        };
        let aliases_label = if crate::i18n::english() {
            format!("Aliases ({alias_total})")
        } else {
            format!("别名 ({alias_total})")
        };
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(16.0))
            .h(px(36.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(theme.line_soft)
            .child(panel_tab_button(
                "commands-tab-commands",
                commands_label,
                tab == PanelTab::Commands,
                theme,
                cx.listener(|this, _, _, cx| {
                    if this.command_panel.tab != PanelTab::Commands {
                        this.command_panel.tab = PanelTab::Commands;
                        this.command_panel.pending_delete = None;
                        this.command_panel.alias_draft = None;
                        this.command_panel.error = None;
                        cx.notify();
                    }
                }),
            ))
            .child(panel_tab_button(
                "commands-tab-aliases",
                aliases_label,
                tab == PanelTab::Aliases,
                theme,
                cx.listener(|this, _, _, cx| {
                    if this.command_panel.tab != PanelTab::Aliases {
                        this.command_panel.tab = PanelTab::Aliases;
                        this.command_panel.pending_delete = None;
                        this.command_panel.draft = None;
                        this.command_panel.error = None;
                        cx.notify();
                    }
                }),
            ))
            .into_any_element()
    }

    pub(super) fn render_alias_list(
        &self,
        theme: &KunTheme,
        query: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = &self.command_panel;
        let can_apply = self.can_apply_aliases(cx);
        let automatic = auto_apply_aliases(cx);
        let ctx = self.command_context(cx);
        let server_names = self.server_name_map(cx);
        let focused_family = ctx.shell_family.as_str();
        let focused_conflicts: Vec<String> = self
            .focused_pane_entity()
            .map(|pane| pane.read(cx).alias_conflicts().to_vec())
            .unwrap_or_default();
        let all_aliases = &panel.state.aliases;
        let scoped_count = all_aliases
            .iter()
            .filter(|alias| alias_applies_to_context(alias, &ctx))
            .count();
        let other_count = all_aliases.len() - scoped_count;
        let show_all = panel.show_all_aliases;
        let mut aliases: Vec<CommandAlias> = all_aliases
            .iter()
            .filter(|alias| show_all || alias_applies_to_context(alias, &ctx))
            .filter(|alias| alias_matches_query(alias, query))
            .cloned()
            .collect();
        aliases.sort_by_key(|alias| {
            (
                !alias_applies_to_context(alias, &ctx),
                alias.scope.priority(),
            )
        });
        // Track highest-priority enabled alias per name in the current context so
        // lower-priority shadowed aliases can display an explicit override badge.
        let mut winning_scope: std::collections::HashMap<String, u8> =
            std::collections::HashMap::new();
        for alias in all_aliases
            .iter()
            .filter(|a| a.enabled && alias_applies_to_context(a, &ctx))
        {
            let key = alias.name.trim().to_ascii_lowercase();
            let prio = alias.scope.priority();
            winning_scope
                .entry(key)
                .and_modify(|best| {
                    if prio < *best {
                        *best = prio;
                    }
                })
                .or_insert(prio);
        }
        let empty = all_aliases.is_empty();
        let none_for_context = !show_all && !empty && scoped_count == 0;
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(12.0))
            .pb(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        compact_button("aliases-apply", tr("应用到当前会话"))
                            .disabled(!can_apply)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_aliases_to_focused(window, cx);
                            })),
                    )
                    .when(other_count > 0 || show_all, |el| {
                        el.child(
                            toggle_button("aliases-show-all", tr("显示全部"), show_all, theme)
                                .on_click(cx.listener(|ws, _, _, cx| {
                                    ws.command_panel.dismiss_delete();
                                    ws.command_panel.show_all_aliases =
                                        !ws.command_panel.show_all_aliases;
                                    cx.notify();
                                })),
                        )
                        .when(!show_all && other_count > 0, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.secondary_text())
                                    .child(hidden_aliases_hint(other_count)),
                            )
                        })
                    }),
            );
        if let Some(err) = panel.error.as_deref() {
            list = list.child(
                div()
                    .flex_shrink_0()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(theme.danger_soft)
                    .text_xs()
                    .text_color(theme.error_text())
                    .child(crate::i18n::error(&err)),
            );
        }
        if aliases.is_empty() {
            let message = if empty {
                tr("为常用命令创建别名，例如 ll → ls -l")
            } else if none_for_context {
                tr("当前终端没有适用的别名")
            } else {
                tr("无匹配命令")
            };
            list = list.child(
                div()
                    .px(px(4.0))
                    .py(px(14.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary_text())
                            .text_center()
                            .child(message),
                    )
                    .when(empty, |el| {
                        el.child(micro_button("aliases-empty-new", tr("新建别名")).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_alias_draft(None, window, cx);
                            }),
                        ))
                    }),
            );
        }
        for alias in aliases {
            let key = format!("alias-item-{}", alias.id);
            let confirming_delete = matches!(
                &panel.pending_delete,
                Some(PendingDelete::Alias(pending)) if pending == &alias.id
            );
            let applies_here =
                !focused_family.is_empty() && alias_applies_to_context(&alias, &ctx);
            let shadowed = alias.enabled
                && alias_applies_to_context(&alias, &ctx)
                && winning_scope
                    .get(&alias.name.trim().to_ascii_lowercase())
                    .is_some_and(|best| *best < alias.scope.priority());
            let scope_badge = match alias.scope {
                ResourceScope::Private => {
                    let srv = server_names
                        .get(&alias.connection_id)
                        .map(String::as_str)
                        .unwrap_or(alias.connection_id.as_str());
                    format!("{} · {srv}", tr("私有"))
                }
                ResourceScope::Group => format!("{} · {}", tr("分组"), alias.server_group),
                ResourceScope::Global => tr("全局").to_owned(),
            };
            let conflict = alias.enabled
                && applies_here
                && !shadowed
                && focused_conflicts
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&alias.name));
            let edit_alias = alias.clone();
            let copy_id = alias.id.clone();
            let delete_id = alias.id.clone();
            let click_delete_id = alias.id.clone();
            let delete_name = alias.name.clone();
            let delete_msg = if crate::i18n::english() {
                format!("Delete alias “{}”?", alias.name)
            } else {
                format!("确定删除别名「{}」？", alias.name)
            };
            let toggle_id = alias.id.clone();
            let card = div()
                .id(SharedString::from(format!("alias-{}", alias.id)))
                .group("alias-card")
                .flex()
                .items_start()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(theme.line_soft)
                .bg(theme.canvas)
                .hover(|el| el.bg(theme.surface_hover))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(theme.primary_soft)
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent_text())
                                        .child(alias.name.clone()),
                                )
                                .child(
                                    Icon::new(IconName::ArrowRight)
                                        .size(px(11.0))
                                        .flex_shrink_0()
                                        .text_color(theme.muted_strong),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family("monospace")
                                        .text_size(px(11.0))
                                        .text_color(if alias.enabled && !conflict {
                                            theme.text
                                        } else {
                                            theme.secondary_text()
                                        })
                                        .child(alias.expansion.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .px(px(4.0))
                                        .py(px(0.5))
                                        .rounded(px(3.0))
                                        .bg(if alias.scope == ResourceScope::Global {
                                            theme.surface
                                        } else {
                                            theme.primary_soft
                                        })
                                        .text_size(px(9.0))
                                        .text_color(if alias.scope == ResourceScope::Global {
                                            theme.secondary_text()
                                        } else {
                                            theme.accent_text()
                                        })
                                        .child(scope_badge),
                                )
                                .children(
                                    alias
                                        .shells
                                        .iter()
                                        .filter(|shell| {
                                            show_all
                                                || focused_family.is_empty()
                                                || shell.as_str() == focused_family
                                        })
                                        .map(|shell| {
                                            let label = shell_label(shell);
                                            div()
                                                .px(px(4.0))
                                                .py(px(0.5))
                                                .rounded(px(3.0))
                                                .border_1()
                                                .border_color(theme.line_soft)
                                                .text_size(px(9.0))
                                                .text_color(theme.secondary_text())
                                                .child(label)
                                        }),
                                )
                                .when(shadowed, |el| {
                                    el.child(
                                        div()
                                            .px(px(4.0))
                                            .py(px(0.5))
                                            .rounded(px(3.0))
                                            .bg(theme.warning_soft)
                                            .text_size(px(9.0))
                                            .text_color(theme.warning_text())
                                            .child(tr("已被更高优先级覆盖")),
                                    )
                                })
                                .when(!alias.enabled, |el| {
                                    el.child(
                                        div()
                                            .px(px(4.0))
                                            .py(px(0.5))
                                            .rounded(px(3.0))
                                            .bg(theme.canvas)
                                            .text_size(px(9.0))
                                            .text_color(theme.secondary_text())
                                            .child(tr("已停用")),
                                    )
                                })
                                .when(!alias.description.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(10.0))
                                            .text_color(theme.secondary_text())
                                            .child(alias.description.clone()),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .child(
                                    small_icon_button(
                                        SharedString::from(format!("alias-edit-{}", alias.id)),
                                        IconName::Pencil,
                                        tr("编辑别名"),
                                    )
                                    .opacity(0.0)
                                    .group_hover("alias-card", |el| el.opacity(1.0))
                                    .focus_visible(|el| el.opacity(1.0))
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.open_alias_draft(
                                                Some(edit_alias.clone()),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .child(
                                    small_icon_button(
                                        SharedString::from(format!("alias-copy-{}", alias.id)),
                                        IconName::Copy,
                                        tr("复制别名"),
                                    )
                                    .opacity(0.0)
                                    .group_hover("alias-card", |el| el.opacity(1.0))
                                    .focus_visible(|el| el.opacity(1.0))
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.duplicate_alias(&copy_id, window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    small_icon_button(
                                        SharedString::from(format!("alias-delete-{}", alias.id)),
                                        IconName::Trash,
                                        tr("删除别名"),
                                    )
                                    .tint(theme.danger_soft, theme.error_text())
                                    .opacity(0.0)
                                    .group_hover("alias-card", |el| el.opacity(1.0))
                                    .focus_visible(|el| el.opacity(1.0))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.command_panel.error = None;
                                            if this.command_panel.pending_delete
                                                == Some(PendingDelete::Alias(
                                                    click_delete_id.clone(),
                                                ))
                                            {
                                                this.command_panel.dismiss_delete();
                                            } else {
                                                this.command_panel.draft = None;
                                                this.command_panel.alias_draft = None;
                                                this.command_panel.pending_delete = Some(
                                                    PendingDelete::Alias(click_delete_id.clone()),
                                                );
                                                this.command_panel.scroll.request("delete".into());
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    Switch::new(SharedString::from(format!(
                                        "alias-enabled-{}",
                                        alias.id
                                    )))
                                    .small()
                                    .checked(alias.enabled)
                                    .tooltip(if automatic {
                                        tr("在所有匹配的会话中启用或停用")
                                    } else {
                                        tr(MANUAL_HINT)
                                    })
                                    .on_change(cx.listener(move |this, enabled, _, cx| {
                                        this.set_alias_enabled(&toggle_id, *enabled, cx);
                                    })),
                                ),
                        )
                        .when(conflict, |el| {
                            el.child(
                                div()
                                    .pr(px(2.0))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.error_text())
                                    .child(tr("当前会话冲突")),
                            )
                        }),
                );
            let card = div()
                .id(SharedString::from(format!("alias-row-{}", alias.id)))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(card)
                .when(confirming_delete, |el| {
                    el.child(render_delete_confirm(
                        &panel.scroll,
                        &format!("alias-{}", delete_id),
                        delete_msg,
                        theme,
                        cx.listener(|this, _, _, cx| {
                            this.command_panel.dismiss_delete();
                            cx.notify();
                        }),
                        cx.listener(move |this, _, window, cx| {
                            this.delete_alias(&delete_id, &delete_name, window, cx);
                        }),
                    ))
                });
            list = list.child(panel.scroll.reveal_start(&key, card));
        }
        list.child(
            div()
                .flex_shrink_0()
                .pt(px(2.0))
                .text_size(px(10.0))
                .text_color(theme.secondary_text())
                .child(if automatic {
                    tr("别名会同步到匹配的会话。切换用户后，确认新 Shell 就绪时会重新检查冲突并应用别名。若未生效，请在空闲提示符下点击「应用到当前会话」。")
                } else {
                    tr(MANUAL_HINT)
                }),
        )
        .into_any_element()
    }

    pub(super) fn render_alias_draft(
        &self,
        theme: &KunTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(draft) = self.command_panel.alias_draft.as_ref() else {
            return div().into_any_element();
        };
        let alias = draft.read(cx);
        let editing = !draft.id.is_empty();
        let live_error = if !alias.name.is_empty() {
            self.validate_alias_draft(&alias).err()
        } else if alias.expansion.is_empty() {
            None
        } else {
            CommandAlias::validate_expansion(&alias.expansion, &alias.shells).err()
        };
        let can_save = !alias.name.is_empty()
            && !alias.expansion.is_empty()
            && live_error.is_none()
            && !alias.shells.is_empty();
        let automatic = auto_apply_aliases(cx);
        let matching = self.matching_alias_sessions(&alias, cx);
        let scope = if !automatic {
            tr(MANUAL_HINT).to_owned()
        } else if crate::i18n::english() {
            let noun = if matching == 1 { "session" } else { "sessions" };
            format!(
                "When enabled, syncs to {matching} matching {noun} in this window and future matching sessions."
            )
        } else {
            format!("启用后将同步到本窗口中 {matching} 个匹配的会话，以及后续匹配的新会话。")
        };
        // A disabled draft should still preview exactly what enabling it will send.
        let preview = CommandAlias {
            enabled: true,
            ..alias
        };
        let previews: Vec<(String, String)> = preview
            .shells
            .iter()
            .filter_map(|shell| {
                alias_injection(std::slice::from_ref(&preview), shell)
                    .map(|injection| (shell_label(shell).to_owned(), injection.line))
            })
            .collect();
        let ctx = self.command_context(cx);
        let (server_groups, servers) = self.server_catalog(cx);
        let workspace = cx.weak_entity();
        let current_scope = draft.scope;
        let has_private = ctx.connection_id.is_some() || !servers.is_empty();
        let has_group = ctx.server_group.is_some() || !server_groups.is_empty();
        let default_conn_id = ctx
            .connection_id
            .clone()
            .or_else(|| servers.first().map(|(id, _)| id.clone()))
            .unwrap_or_default();
        let default_group = ctx
            .server_group
            .clone()
            .or_else(|| server_groups.first().cloned())
            .unwrap_or_default();
        let scope_btn =
            |scope: ResourceScope, id: &'static str, label: &'static str, enabled: bool| {
                let conn_fallback = default_conn_id.clone();
                let group_fallback = default_group.clone();
                toggle_button(id, tr(label), current_scope == scope, theme)
                    .flex_1()
                    .min_w_0()
                    .px(px(4.0))
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(draft) = this.command_panel.alias_draft.as_mut() else {
                            return;
                        };
                        draft.scope = scope;
                        match scope {
                            ResourceScope::Private => {
                                if draft.connection_id.is_empty() {
                                    draft.connection_id = conn_fallback.clone();
                                }
                            }
                            ResourceScope::Group => {
                                if draft.server_group.is_empty() {
                                    draft.server_group = group_fallback.clone();
                                }
                            }
                            ResourceScope::Global => {}
                        }
                        this.command_panel.error = None;
                        cx.notify();
                    }))
            };
        let scope_picker = match current_scope {
            ResourceScope::Private => {
                let label = servers
                    .iter()
                    .find(|(id, _)| id == &draft.connection_id)
                    .map(|(_, name)| name.clone())
                    .or_else(|| {
                        (ctx.connection_id.as_deref() == Some(draft.connection_id.as_str()))
                            .then(|| ctx.server_name.clone())
                            .flatten()
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        if draft.connection_id.is_empty() {
                            tr("选择服务器").to_owned()
                        } else {
                            draft.connection_id.clone()
                        }
                    });
                let list = servers.clone();
                let ws = workspace.clone();
                Some(
                    micro_button("alias-scope-server-picker", label)
                        .ghost()
                        .w_full()
                        .justify_between()
                        .border_1()
                        .border_color(theme.line_soft)
                        .bg(theme.surface)
                        .icon(IconName::Server)
                        .dropdown_caret(true)
                        .disabled(list.is_empty())
                        .dropdown_menu(move |menu, _, _| {
                            list.iter().fold(menu, |menu, (id, name)| {
                                let id = id.clone();
                                let ws = ws.clone();
                                menu.item(PopupMenuItem::new(name.clone()).on_click(
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |this, cx| {
                                            if let Some(draft) =
                                                this.command_panel.alias_draft.as_mut()
                                            {
                                                draft.connection_id = id.clone();
                                                this.command_panel.error = None;
                                                cx.notify();
                                            }
                                        });
                                    },
                                ))
                            })
                        })
                        .into_any_element(),
                )
            }
            ResourceScope::Group => {
                let label = if draft.server_group.is_empty() {
                    tr("选择服务器分组").to_owned()
                } else {
                    draft.server_group.clone()
                };
                let list = server_groups.clone();
                let ws = workspace.clone();
                Some(
                    micro_button("alias-scope-group-picker", label)
                        .ghost()
                        .w_full()
                        .justify_between()
                        .border_1()
                        .border_color(theme.line_soft)
                        .bg(theme.surface)
                        .icon(IconName::Folder)
                        .dropdown_caret(true)
                        .disabled(list.is_empty())
                        .dropdown_menu(move |menu, _, _| {
                            list.iter().fold(menu, |menu, grp| {
                                let grp = grp.clone();
                                let ws = ws.clone();
                                menu.item(PopupMenuItem::new(grp.clone()).on_click(
                                    move |_, _, cx| {
                                        let _ = ws.update(cx, |this, cx| {
                                            if let Some(draft) =
                                                this.command_panel.alias_draft.as_mut()
                                            {
                                                draft.server_group = grp.clone();
                                                this.command_panel.error = None;
                                                cx.notify();
                                            }
                                        });
                                    },
                                ))
                            })
                        })
                        .into_any_element(),
                )
            }
            ResourceScope::Global => None,
        };
        let form = div()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.line)
            .bg(theme.canvas)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing {
                        tr("编辑别名")
                    } else {
                        tr("新建别名")
                    }),
            )
            .when(draft.from_history, |el| {
                el.child(
                    div()
                        .id("alias-history-notice")
                        .text_xs()
                        .text_color(theme.secondary_text())
                        .child(super::super::history_save_notice())
                        .test_support(),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(tr("别名")),
                    )
                    .child(Input::new(&draft.name).small().aria_label(tr("别名"))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(tr("展开为")),
                    )
                    .child(
                        Input::new(&draft.expansion)
                            .small()
                            .aria_label(tr("展开为")),
                    ),
            )
            .when_some(live_error, |el, message| {
                el.child(
                    div()
                        .id("alias-live-error")
                        .text_xs()
                        .text_color(theme.error_text())
                        .child(crate::i18n::error(&message))
                        .test_support(),
                )
            })
            .child(
                Input::new(&draft.description)
                    .small()
                    .aria_label(tr("说明（可选）")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(tr("适用范围")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(5.0))
                            .child(scope_btn(
                                ResourceScope::Private,
                                "alias-scope-private",
                                "服务器私有",
                                has_private,
                            ))
                            .child(scope_btn(
                                ResourceScope::Group,
                                "alias-scope-group",
                                "分组共享",
                                has_group,
                            ))
                            .child(scope_btn(
                                ResourceScope::Global,
                                "alias-scope-global",
                                "全局",
                                true,
                            )),
                    )
                    .children(scope_picker),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(tr("适用 Shell")),
                    )
                    .child(div().flex().flex_wrap().gap(px(4.0)).children(
                        ALIAS_SHELLS.iter().map(|shell| {
                            let shell = (*shell).to_owned();
                            let selected = draft.shells.contains(&shell);
                            toggle_button(
                                SharedString::from(format!("alias-shell-{shell}")),
                                shell_label(&shell),
                                selected,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(draft) = this.command_panel.alias_draft.as_mut() {
                                        if let Some(index) =
                                            draft.shells.iter().position(|item| item == &shell)
                                        {
                                            draft.shells.remove(index);
                                        } else {
                                            draft.shells.push(shell.clone());
                                        }
                                    }
                                    this.command_panel.error = None;
                                    cx.notify();
                                },
                            ))
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(if automatic {
                                tr("启用并同步")
                            } else {
                                tr("启用")
                            }),
                    )
                    .child(
                        Switch::new("alias-draft-enabled")
                            .small()
                            .checked(draft.enabled)
                            .on_change(cx.listener(|this, enabled, _, cx| {
                                if let Some(draft) = this.command_panel.alias_draft.as_mut() {
                                    draft.enabled = *enabled;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(scope),
            )
            .child(div().flex_shrink_0().h(px(1.0)).bg(theme.line_soft))
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.secondary_text())
                    .child(tr("注入预览")),
            )
            .when(previews.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme.secondary_text())
                        .child(tr("填写有效的别名、展开内容并选择 Shell 后显示注入命令。")),
                )
            })
            .children(previews.into_iter().map(|(shell, line)| {
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.secondary_text())
                            .child(shell),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.line_soft)
                            .font_family("monospace")
                            .text_size(px(10.0))
                            .text_color(theme.text)
                            .child(line),
                    )
            }))
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme.secondary_text())
                    .child(tr(
                        "别名仅在当前 Shell 中定义，不会修改 Shell 启动文件或注册表。",
                    )),
            );
        let editor = div()
            .id("alias-editor")
            .min_h_0()
            .overflow_y_scroll()
            .child(form);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .child(editor)
            .when_some(self.command_panel.error.as_deref(), |el, err| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(theme.error_text())
                        .child(crate::i18n::error(err)),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .gap(px(5.0))
                    .child(
                        compact_button("alias-cancel", tr("取消")).on_click(cx.listener(
                            |workspace, _, window, cx| {
                                workspace.command_panel.alias_draft = None;
                                workspace.command_panel.error = None;
                                workspace.focus_command_search(window, cx);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        action_button("alias-save", tr("保存"))
                            .h(px(28.0))
                            .primary()
                            .disabled(!can_save)
                            .on_click(cx.listener(|workspace, _, window, cx| {
                                workspace.save_alias_draft(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        TestAppContext, VisualTestContext, WeakEntity, base::Root, size, test::TestWindowExt,
    };
    use std::sync::Arc;

    use crate::persistence::DesktopRuntime;

    fn alias_workspace(
        cx: &mut TestAppContext,
    ) -> (
        Entity<TerminalWorkspace>,
        tempfile::TempDir,
        &mut VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = kun_core::ConfigStore::at(dir.path().join("config.json"));
        let state = store
            .update_commands(|state| {
                state.aliases.push(CommandAlias {
                    id: "a1".into(),
                    name: "ll".into(),
                    expansion: "ls -l".into(),
                    description: "list".into(),
                    shells: vec!["posix".into()],
                    enabled: true,
                    ..Default::default()
                });
            })
            .unwrap();
        cx.update(|app| {
            app.set_global(DesktopRuntime::with_config(store));
            gpui_kit::init(app);
            app.set_reduce_motion(true);
        });
        let mut ws = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut view = TerminalWorkspace::new(
                    Arc::new(kun_core::InProcessBackend::new()),
                    crate::theme::ThemeMode::Light,
                    14.,
                    state,
                    WeakEntity::new_invalid(),
                    window,
                    cx,
                );
                view.drawer = Some(crate::terminal_workspace::Drawer::Commands);
                view
            });
            ws = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.simulate_resize(size(px(860.), px(436.)));
        (ws.unwrap(), dir, cx)
    }

    fn draw(window: &mut Window, cx: &mut App) {
        window.render_frame(cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    }

    #[gpui_kit::test]
    fn alias_tab_lists_validates_and_saves_aliases(cx: &mut TestAppContext) {
        let (ws, dir, cx) = alias_workspace(cx);
        cx.update(|window, cx| {
            draw(window, cx);
            window.click("commands-tab-aliases", cx);
            draw(window, cx);
            assert!(window.find("aliases-apply").bounds().size.width > px(0.));
        });

        // Open a new alias draft from the panel and enter an alias that
        // conflicts with the existing `ll` in the same shell.
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| ws.open_alias_draft(None, window, cx));
            draw(window, cx);
            let (name, expansion) = {
                let draft = ws.read(cx).command_panel.alias_draft.as_ref().unwrap();
                (draft.name.clone(), draft.expansion.clone())
            };
            name.update(cx, |input, cx| input.set_value("ll", window, cx));
            expansion.update(cx, |input, cx| input.set_value("ls -la", window, cx));
            ws.update(cx, |ws, cx| ws.save_alias_draft(window, cx));
            draw(window, cx);
            assert_eq!(ws.read(cx).command_panel.state.aliases.len(), 1);
            assert!(ws.read(cx).command_panel.error.is_some());
            assert!(ws.read(cx).command_panel.alias_draft.is_some());
        });

        // Change the name to a unique one and save.
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                let (name, expansion) = {
                    let draft = ws.command_panel.alias_draft.as_ref().unwrap();
                    (draft.name.clone(), draft.expansion.clone())
                };
                name.update(cx, |input, cx| input.set_value("la", window, cx));
                expansion.update(cx, |input, cx| input.set_value("ls -la", window, cx));
                ws.save_alias_draft(window, cx);
            });
            draw(window, cx);
            let aliases = &ws.read(cx).command_panel.state.aliases;
            assert_eq!(aliases.len(), 2);
            assert!(
                aliases
                    .iter()
                    .any(|a| a.name == "la" && a.expansion == "ls -la")
            );
            assert!(ws.read(cx).command_panel.alias_draft.is_none());
        });

        let raw = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
        assert!(raw.contains("\"la\"") && raw.contains("ls -la"));
    }

    #[gpui_kit::test]
    fn alias_apply_button_fits_inside_narrow_drawer_in_english(cx: &mut TestAppContext) {
        let (_ws, _dir, cx) = alias_workspace(cx);
        cx.update(|window, cx| {
            crate::i18n::set_language("en", cx);
            draw(window, cx);
            window.click("commands-tab-aliases", cx);
            draw(window, cx);
            let close = window.find("commands-close").bounds();
            let apply = window.find("aliases-apply").bounds();
            let tab = window.find("commands-tab-aliases").bounds();
            crate::i18n::set_language("zh", cx);
            assert!(apply.size.width > px(0.));
            assert!(
                apply.right() <= close.right(),
                "apply button right {:?} overflowed drawer right {:?}",
                apply.right(),
                close.right()
            );
            assert!(
                apply.top() >= tab.bottom(),
                "apply button {:?} should sit below the tab bar {:?}",
                apply,
                tab
            );
        });
    }

    #[test]
    fn aliases_are_filtered_by_shell_family() {
        let posix = CommandAlias {
            shells: vec!["posix".into()],
            ..Default::default()
        };
        let powershell = CommandAlias {
            shells: vec!["powershell".into()],
            ..Default::default()
        };
        let both = CommandAlias {
            shells: vec!["posix".into(), "powershell".into()],
            ..Default::default()
        };
        assert!(alias_applies_to(&posix, "posix"));
        assert!(!alias_applies_to(&powershell, "posix"));
        assert!(alias_applies_to(&both, "posix"));
        assert!(alias_applies_to(&powershell, "powershell"));
        assert!(alias_applies_to(&powershell, ""));
    }

    #[gpui_kit::test]
    fn history_commands_prefill_quick_command_and_alias_drafts(cx: &mut TestAppContext) {
        let (ws, _dir, cx) = alias_workspace(cx);
        cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                ws.new_command_from_history("git status -sb".into(), "Demo", 1, window, cx)
            });
            let ws = ws.read(cx);
            let draft = ws.command_panel.draft.as_ref().expect("command draft");
            assert_eq!(draft.title.read(cx).value(), "git");
            let command = draft.command.as_ref().expect("plain command");
            assert_eq!(command.body.read(cx).value(), "git status -sb");
            assert_eq!(command.description.read(cx).value(), "来自 Demo 的历史命令");
        });

        cx.update(|window, cx| {
            ws.update(cx, |ws, _| ws.command_panel.draft = None);
            ws.update(cx, |ws, cx| {
                ws.new_alias_from_history("ls -la".into(), Some("posix".into()), window, cx)
            });
            let ws = ws.read(cx);
            let draft = ws.command_panel.alias_draft.as_ref().expect("alias draft");
            assert_eq!(draft.name.read(cx).value(), "");
            assert_eq!(draft.expansion.read(cx).value(), "ls -la");
            assert_eq!(draft.shells, vec!["posix".to_string()]);
            assert!(!draft.enabled);
            assert!(draft.from_history);
            assert!(ws.command_panel.draft.is_none());
        });

        // Multi-line commands are rejected for aliases.
        cx.update(|window, cx| {
            ws.update(cx, |ws, _| ws.command_panel.alias_draft = None);
            ws.update(cx, |ws, cx| {
                ws.new_alias_from_history("echo a\necho b".into(), None, window, cx)
            });
            assert!(ws.read(cx).command_panel.alias_draft.is_none());
        });
    }

    #[gpui_kit::test]
    fn history_alias_preflights_expansion_before_naming(cx: &mut TestAppContext) {
        let (ws, _dir, cx) = alias_workspace(cx);
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                ws.new_alias_from_history("dir | more".into(), None, window, cx);
                ws.new_alias_from_history("pwd".into(), Some("posix".into()), window, cx);
            });
            draw(window, app);
            let draft = ws.read(app).command_panel.alias_draft.as_ref().unwrap();
            assert!(draft.shells.is_empty());
            assert_eq!(draft.expansion.read(app).value(), "dir | more");
            let expansion = draft.expansion.clone();
            assert!(window.try_find("alias-history-notice").is_some());
            assert!(window.try_find("alias-live-error").is_some());
            ws.update(app, |ws, _| {
                ws.command_panel.alias_draft.as_mut().unwrap().shells = vec!["cmd".into()];
            });
            draw(window, app);
            assert!(window.try_find("alias-live-error").is_some());
            for (text, invalid) in [("x".repeat(513), true), ("dir /a".into(), false)] {
                expansion.update(app, |input, cx| input.set_value(text, window, cx));
                draw(window, app);
                assert_eq!(window.try_find("alias-live-error").is_some(), invalid);
            }
        });
    }

    #[gpui_kit::test]
    fn history_alias_requires_opt_in_and_syncs_only_to_matching_shells(cx: &mut TestAppContext) {
        use crate::terminal_view::TerminalView;
        use kun_terminal::{PtyError, PtyEvent, TerminalTransport};

        struct Sink(async_channel::Sender<Vec<u8>>);
        impl TerminalTransport for Sink {
            fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
                self.0.try_send(bytes.to_vec()).unwrap();
                Ok(())
            }
            fn resize(&self, _: u16, _: u16) -> Result<(), PtyError> {
                Ok(())
            }
            fn close(&self) {}
        }

        let (ws, _dir, cx) = alias_workspace(cx);
        let mut sessions = Vec::new();
        for (name, family) in [("a", "posix"), ("b", "posix"), ("c", "powershell")] {
            let (input, writes) = async_channel::unbounded();
            let (output, events) = async_channel::unbounded();
            cx.update(|window, app| {
                let pane = app.new(|cx| {
                    let mut view = TerminalView::new(
                        name.into(),
                        name.into(),
                        name,
                        Some(name.into()),
                        Arc::new(Sink(input)),
                        crate::theme::ThemeMode::Light,
                        14.,
                        cx,
                    );
                    view.shell = family.into();
                    view.start_output(events, false, cx);
                    view
                });
                ws.update(app, |ws, cx| {
                    ws.insert_tab(name.into(), pane, name.into(), window, cx)
                });
            });
            output
                .try_send(PtyEvent::Data(b"u@host ~ % ".to_vec()))
                .unwrap();
            cx.run_until_parked();
            sessions.push((output, writes));
        }
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                assert_eq!(ws.focused_shell_family(cx), "powershell");
                ws.command_panel
                    .search
                    .update(cx, |i, cx| i.set_value("docker", window, cx));
                ws.new_alias_from_history("git status".into(), Some("posix".into()), window, cx);
                let draft = ws.command_panel.alias_draft.as_ref().unwrap();
                assert_eq!(draft.shells, ["posix"]);
                assert_eq!(ws.matching_alias_sessions(&draft.read(cx), cx), 2);
                draft.name.update(cx, |i, cx| i.set_value("gs", window, cx));
                ws.save_alias_draft(window, cx);
            });
            draw(window, app);
            let panel = &ws.read(app).command_panel;
            assert!(panel.search.read(app).value().is_empty());
            assert!(panel.show_all_aliases);
            let alias = panel.state.aliases.last().unwrap();
            assert_eq!(alias.name, "gs");
            assert!(!alias.enabled);
            let id = alias.id.clone();
            let row = SharedString::from(format!("alias-enabled-{id}"));
            assert!(window.try_find(row.clone()).is_some());
            assert!(sessions.iter().all(|(_, writes)| writes.is_empty()));
            ws.update(app, |ws, cx| ws.set_alias_enabled(&id, true, cx));
            for (_, writes) in &sessions[..2] {
                let line = writes.try_recv().unwrap();
                assert!(String::from_utf8_lossy(&line).contains("alias gs='git status'"));
                assert!(writes.is_empty());
            }
            assert!(sessions[2].1.is_empty());
            window.click("aliases-show-all", app);
            draw(window, app);
            assert!(window.try_find(row).is_none());
        });
        // A conflict in one of the matching sessions must not disable the
        // global switch. Turning it off must only remove our own definition.
        for (index, response) in [
            "\r\n__KUN_ALIAS_EXISTS__ gs\r\nu@host ~ % ",
            "\r\nu@host ~ % ",
        ]
        .iter()
        .enumerate()
        {
            sessions[index]
                .0
                .try_send(PtyEvent::Data(response.as_bytes().to_vec()))
                .unwrap();
        }
        cx.run_until_parked();
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                ws.select_tab(Some(ws.tabs[0].id.clone()), cx);
                assert_eq!(
                    ws.focused_pane_entity().unwrap().read(cx).alias_conflicts(),
                    &["gs"]
                );
            });
            draw(window, app);
            let alias = ws.read(app).command_panel.state.aliases.last().unwrap();
            let toggle = SharedString::from(format!("alias-enabled-{}", alias.id));
            assert_eq!(window.find(toggle.clone()).checked(), Some(true));
            window.click(toggle, app);
            assert!(
                !ws.read(app)
                    .command_panel
                    .state
                    .aliases
                    .last()
                    .unwrap()
                    .enabled
            );
            let first = sessions[0].1.try_recv().unwrap();
            let second = sessions[1].1.try_recv().unwrap();
            assert!(!String::from_utf8_lossy(&first).contains("unalias gs"));
            assert!(String::from_utf8_lossy(&second).contains("unalias gs"));
            assert!(sessions[2].1.is_empty());
        });

        // With automatic application off, editing only updates the saved
        // configuration. Manual application can also remove the last alias.
        for (output, _) in &sessions[..2] {
            output
                .try_send(PtyEvent::Data(b"\r\nu@host ~ % ".to_vec()))
                .unwrap();
        }
        cx.run_until_parked();
        cx.update(|_, app| app.set_global(crate::persistence::AutoApplyAliases(false)));
        cx.update(|window, app| {
            ws.update(app, |ws, cx| ws.set_alias_enabled("a1", false, cx));
            assert!(sessions.iter().all(|(_, writes)| writes.is_empty()));
            assert!(ws.read(app).can_apply_aliases(app));
            draw(window, app);
            window.click("aliases-apply", app);
            let line = sessions[0].1.try_recv().unwrap();
            assert!(String::from_utf8_lossy(&line).contains("unalias ll"));
            assert!(sessions.iter().all(|(_, writes)| writes.is_empty()));
        });
    }
}
