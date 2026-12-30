use gpui_kit::assets::IconName;
use gpui_kit::base::CheckboxState;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{AnyElement, App, FontWeight, Hsla, SharedString, WeakEntity, div, prelude::*, px};
use kun_core::ConfigLoadResult;
use kun_core::config::transfer::{ExportFormat, ImportSourceKind};

use crate::app::KunTerminalApp;
use crate::app::connection_migration::{
    ConnectionMigrationUi, DuplicateAction, ImportGroupMode, ImportRowKind, MigrationPane,
    MigrationPreview, MigrationResult, MigrationRow, MigrationSource,
};
use crate::theme::KunTheme;
use crate::views::controls::{compact_button, styled_checkbox, toggle_button};

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { zh }
}

fn chip(_theme: &KunTheme, label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> AnyElement {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(999.0))
        .bg(bg)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(label.into())
        .into_any_element()
}

fn notice(theme: &KunTheme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(8.0))
        .bg(theme.primary_soft)
        .border_1()
        .border_color(theme.primary)
        .text_size(px(11.5))
        .text_color(theme.accent_text())
        .child(Icon::new(IconName::Info).size(px(14.0)).text_color(theme.accent_text()))
        .child(div().child(t(
            "密码、私钥口令和私钥文件不会导入或导出；首次连接时需重新填写凭据。",
            "Passwords, key passphrases and private keys are never imported or exported. Fill them in on first connect.",
        )))
        .into_any_element()
}

fn message_banner(theme: &KunTheme, ok: bool, message: &str) -> AnyElement {
    let (icon, color, background) = if ok {
        (IconName::CircleCheck, theme.success_text(), theme.success_soft)
    } else {
        (IconName::CircleAlert, theme.error_text(), theme.danger_soft)
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .w_full()
        .min_w_0()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(color.opacity(0.22))
        .bg(background)
        .text_size(px(11.5))
        .line_height(px(18.0))
        .text_color(color)
        .child(div().flex_shrink_0().pt(px(2.)).child(Icon::new(icon).size(px(14.)).text_color(color)))
        .child(div().flex_1().min_w_0().whitespace_normal().child(message.to_owned()))
        .into_any_element()
}

fn page_header(theme: &KunTheme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text)
                        .child(t("连接迁移", "Connection migration")),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "从常见的 SSH 客户端导入连接，或导出为其他客户端格式。导入前可预览和勾选。",
                            "Import from common SSH clients or export to other client formats. Preview before importing.",
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(999.0))
                .border_1()
                .border_color(theme.line_soft)
                .bg(theme.surface)
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(Icon::new(IconName::Lock).size(px(12.0)))
                .child(t("仅在本机处理", "Processed locally")),
        )
        .into_any_element()
}

fn pane_tab(
    theme: &KunTheme,
    id: &'static str,
    label: &'static str,
    active: bool,
    pane: MigrationPane,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .h(px(36.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .border_b_2()
        .border_color(if active { theme.primary } else { theme.line })
        .text_size(px(13.0))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active {
            theme.accent_text()
        } else {
            theme.secondary_text()
        })
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            let _ = app.update(cx, |app, cx| app.set_migration_pane(pane, cx));
        })
        .child(label)
        .into_any_element()
}

fn tabs(
    theme: &KunTheme,
    migration: &ConnectionMigrationUi,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    div()
        .flex()
        .gap(px(2.0))
        .border_b_1()
        .border_color(theme.line)
        .child(pane_tab(
            theme,
            "migration-tab-import",
            t("导入连接", "Import"),
            migration.pane == MigrationPane::Import,
            MigrationPane::Import,
            app.clone(),
        ))
        .child(pane_tab(
            theme,
            "migration-tab-export",
            t("导出连接", "Export"),
            migration.pane == MigrationPane::Export,
            MigrationPane::Export,
            app,
        ))
        .into_any_element()
}

pub(super) fn render(
    theme: &KunTheme,
    info: &ConfigLoadResult,
    migration: &ConnectionMigrationUi,
    app: WeakEntity<KunTerminalApp>,
    _cx: &App,
) -> AnyElement {
    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .w_full()
        .min_w_0()
        .child(page_header(theme))
        .child(tabs(theme, migration, app.clone()))
        .child(notice(theme));
    if migration.pane == MigrationPane::Import
        && let Some((ok, message)) = migration.message.as_deref()
    {
        root = root.child(message_banner(theme, *ok, message));
    }
    root.child(match migration.pane {
        MigrationPane::Import => render_import_pane(theme, info, migration, app),
        MigrationPane::Export => render_export_pane(theme, info, migration, app),
    })
    .into_any_element()
}

fn section_heading(theme: &KunTheme, title: &'static str, hint: &'static str) -> AnyElement {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(hint),
        )
        .into_any_element()
}

fn render_import_pane(
    theme: &KunTheme,
    info: &ConfigLoadResult,
    migration: &ConnectionMigrationUi,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    if let Some(preview) = &migration.preview {
        return render_preview(theme, preview, app);
    }
    if let Some(result) = &migration.result {
        return render_result(theme, result, app);
    }
    let rescan = app.clone();
    let source_grid = div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(
            migration
                .sources
                .iter()
                .map(|source| render_source_card(theme, source, app.clone())),
        )
        .into_any_element();
    let file_app = app.clone();
    let file_row = div()
        .id("migration-file-import")
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .cursor_pointer()
        .hover(|el| el.border_color(theme.primary))
        .on_click(move |_, window, cx| {
            let _ = file_app.update(cx, |app, cx| {
                app.pick_migration_import_path(None, window, cx);
            });
        })
        .child(
            div()
                .size(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(theme.muted_soft)
                .child(Icon::new(IconName::Plus).size(px(16.0)).text_color(theme.secondary_text())),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(t("从本地文件导入", "Import from local files")),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "支持 KunTerminal JSON、OpenSSH config、Xshell .xsh、CSV / Excel 等格式",
                            "KunTerminal JSON, OpenSSH config, Xshell .xsh, CSV / Excel and more",
                        )),
                ),
        )
        .child(
            compact_button("migration-file-choose", t("选择文件…", "Choose files…"))
                .border_1()
                .border_color(theme.line),
        )
        .into_any_element();

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(section_heading(
                    theme,
                    t("选择导入来源", "Choose an import source"),
                    t("已自动检测本机客户端", "Detected on this machine"),
                ))
                .child(
                    compact_button("migration-rescan", t("重新检测", "Rescan"))
                        .border_1()
                        .border_color(theme.line)
                        .on_click(move |_, _, cx| {
                            let _ = rescan.update(cx, |app, cx| app.refresh_migration_sources(cx));
                        }),
                ),
        )
        .child(source_grid)
        .child(file_row)
        .child(render_csv_template_row(theme, app.clone()))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(
                    if crate::i18n::english() {
                        format!(
                            "{} connections are configured; imported connections are added to the connection list and marked as recently imported.",
                            info.state.connections.len()
                        )
                    } else {
                        format!(
                            "当前已配置 {} 个连接；导入的连接会进入连接列表，并标记为「最近导入」。",
                            info.state.connections.len()
                        )
                    },
                ),
        )
        .into_any_element()
}

fn source_format_hint(kind: ImportSourceKind) -> &'static str {
    if crate::i18n::english() {
        match kind {
            ImportSourceKind::Xshell => ".xsh session files",
            ImportSourceKind::OpenSsh => "~/.ssh/config",
            ImportSourceKind::FinalShell => "conn/*.json",
            ImportSourceKind::MobaXterm => "MobaXterm.ini",
            ImportSourceKind::SecureCrt => "Sessions folder",
            ImportSourceKind::Tabby => "config.yaml",
            ImportSourceKind::WindTerm => "Config folder",
            ImportSourceKind::Csv => "CSV / XLSX spreadsheet",
        }
    } else {
        kind.format_hint()
    }
}

fn source_logo(theme: &KunTheme, kind: ImportSourceKind) -> AnyElement {
    let (label, bg, fg) = match kind {
        ImportSourceKind::Xshell => ("X", theme.primary_soft, theme.accent_text()),
        ImportSourceKind::OpenSsh => ("SSH", theme.success_soft, theme.success_text()),
        ImportSourceKind::FinalShell => ("F", theme.primary_soft, theme.accent_text()),
        ImportSourceKind::MobaXterm => ("M", theme.muted_soft, theme.secondary_text()),
        ImportSourceKind::SecureCrt => ("S", theme.success_soft, theme.success_text()),
        ImportSourceKind::Tabby => ("T", theme.warning_soft, theme.warning_text()),
        ImportSourceKind::WindTerm => ("W", theme.primary_soft, theme.accent_text()),
        ImportSourceKind::Csv => ("CSV", theme.primary_soft, theme.accent_text()),
    };
    div()
        .size(px(32.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .bg(bg)
        .text_size(px(if label.len() > 1 { 9.0 } else { 13.0 }))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .child(label)
        .into_any_element()
}

fn render_csv_template_row(theme: &KunTheme, app: WeakEntity<KunTerminalApp>) -> AnyElement {
    let download_app = app;
    div()
        .id("migration-template-row")
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .child(
            div()
                .size(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .bg(theme.primary_soft)
                .text_size(px(14.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.accent_text())
                .child("↓"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(t(
                            "CSV / Excel 导入模板",
                            "CSV / Excel import template",
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "首行表头，可直接用 Excel 填写；密码与私钥口令不要写入模板",
                            "Header row included, editable in Excel; never write passwords or key passphrases into the template",
                        )),
                ),
        )
        .child(
            compact_button(
                "migration-template-download",
                t("下载模板 (.csv)", "Download template (.csv)"),
            )
            .border_1()
            .border_color(theme.line)
            .on_click(move |_, _, cx| {
                let _ = download_app.update(cx, |app, cx| {
                    app.download_migration_template(cx);
                });
            }),
        )
        .into_any_element()
}

fn render_source_card(
    theme: &KunTheme,
    source: &MigrationSource,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let kind = source.kind;
    let detected = source.path.is_some() && source.connection_count > 0;
    let is_csv = kind == ImportSourceKind::Csv;
    let status = if detected {
        format!(
            "{} {} {}",
            t("已检测到", "Detected"),
            source.connection_count,
            t("个连接", "connections")
        )
    } else if is_csv {
        t(
            "模板可下载 · 手动选择",
            "Template available · choose manually",
        )
        .to_owned()
    } else {
        t("未检测到 · 手动选择", "Not found · choose manually").to_owned()
    };
    let click_app = app;
    div()
        .id(SharedString::from(format!(
            "migration-source-{}",
            kind.id()
        )))
        .flex()
        .items_center()
        .gap(px(10.0))
        .w(px(232.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line_soft)
        .bg(theme.surface)
        .cursor_pointer()
        .hover(|el| el.border_color(theme.primary))
        .on_click(move |_, window, cx| {
            let _ = click_app.update(cx, |app, cx| {
                app.open_migration_source(kind, window, cx);
            });
        })
        .child(source_logo(theme, kind))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(kind.label()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.secondary_text())
                        .child(source_format_hint(kind)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .text_color(if detected {
                            theme.success_text()
                        } else if is_csv {
                            theme.accent_text()
                        } else {
                            theme.secondary_text()
                        })
                        .child(div().size(px(5.0)).rounded(px(999.0)).bg(if detected {
                            theme.success
                        } else if is_csv {
                            theme.primary
                        } else {
                            theme.muted
                        }))
                        .child(status),
                ),
        )
        .child(
            Icon::new(IconName::ChevronRight)
                .size(px(14.0))
                .text_color(theme.secondary_text()),
        )
        .into_any_element()
}

fn render_preview(
    theme: &KunTheme,
    preview: &MigrationPreview,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let title = if crate::i18n::english() {
        format!("Import from {}", preview.source_name)
    } else {
        format!("从 {} 导入", preview.source_name)
    };
    let selected_count = preview.rows.iter().filter(|row| row.selected).count();
    let back_app = app.clone();
    let title_block = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            compact_button(
                "migration-preview-back",
                t("‹ 连接迁移", "‹ Connection migration"),
            )
            .ghost()
            .on_click(move |_, _, cx| {
                let _ = back_app.update(cx, |app, cx| app.migration_cancel_preview(cx));
            }),
        )
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.secondary_text())
                .child(format!(
                    "{} · {} {} · {}",
                    preview.source_name,
                    preview
                        .rows
                        .iter()
                        .filter(|row| row.kind != ImportRowKind::Invalid)
                        .count(),
                    t("个连接", "connections"),
                    preview.source_path.display()
                )),
        )
        .into_any_element();

    let csv_template = preview.is_csv.then(|| {
        let app = app.clone();
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.line_soft)
            .bg(theme.surface_strong)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(t("先下载导入模板", "Download the import template first")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.secondary_text())
                            .child(t(
                                "首行表头：name, host, port, username, auth_type, private_key_path, group, jump_host；支持 .csv / .xlsx，密码与私钥口令不要写入。",
                                "Header: name, host, port, username, auth_type, private_key_path, group, jump_host; supports .csv / .xlsx, never include credentials.",
                            )),
                    ),
            )
            .child(
                compact_button(
                    "migration-preview-template",
                    t("下载导入模板 (.csv)", "Download template (.csv)"),
                )
                .border_1()
                .border_color(theme.line)
                .on_click(move |_, _, cx| {
                    let _ = app.update(cx, |app, cx| app.download_migration_template(cx));
                }),
            )
    });

    let group_buttons = {
        let source = preview.source_name.clone();
        let entries = vec![
            (
                ImportGroupMode::Keep,
                t("保留原分组", "Keep original groups").to_owned(),
            ),
            (
                ImportGroupMode::Single,
                if crate::i18n::english() {
                    format!("Put all in \"{source}\"")
                } else {
                    format!("全部放入「{source}」分组")
                },
            ),
            (
                ImportGroupMode::None,
                t("不指定分组", "No group").to_owned(),
            ),
        ];
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .children(entries.into_iter().map(|(mode, label)| {
                let a = app.clone();
                toggle_button(
                    SharedString::from(match mode {
                        ImportGroupMode::Keep => "migration-group-keep",
                        ImportGroupMode::Single => "migration-group-single",
                        ImportGroupMode::None => "migration-group-none",
                    }),
                    label,
                    preview.group_mode == mode,
                    theme,
                )
                .on_click(move |_, _, cx| {
                    let _ = a.update(cx, |app, cx| app.migration_set_group_mode(mode, cx));
                })
            }))
            .into_any_element()
    };
    let backup_app = app.clone();
    let backup_switch = Switch::new("migration-backup")
        .small()
        .checked(preview.backup)
        .on_change(move |enabled, _, cx| {
            let _ = backup_app.update(cx, |app, cx| app.migration_toggle_backup(*enabled, cx));
        });

    let selectable_indices: Vec<usize> = preview
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.kind == ImportRowKind::New
                || (row.kind == ImportRowKind::Duplicate && row.action != DuplicateAction::Skip)
        })
        .map(|(index, _)| index)
        .collect();
    let all_selected = !selectable_indices.is_empty()
        && selectable_indices
            .iter()
            .all(|index| preview.rows[*index].selected);
    let select_all_app = app.clone();
    let select_all = styled_checkbox(
        "migration-select-all",
        if all_selected {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        },
        selectable_indices.is_empty(),
        theme,
    )
    .on_change(move |state, _, _, cx| {
        let checked = state == CheckboxState::Checked;
        let _ = select_all_app.update(cx, |app, cx| {
            app.migration_select_all(checked, cx);
        });
    });

    let header = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .h(px(32.0))
        .bg(theme.surface_strong)
        .border_b_1()
        .border_color(theme.line_soft)
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.secondary_text())
        .child(div().w(px(22.0)).flex().justify_center().child(select_all))
        .child(
            div()
                .flex_1()
                .min_w(px(110.0))
                .child(t("连接", "Connection")),
        )
        .child(div().w(px(124.0)).child(t("地址", "Address")))
        .child(div().w(px(68.0)).child(t("用户名", "User")))
        .child(div().w(px(46.0)).child(t("认证", "Auth")))
        .child(div().w(px(66.0)).child(t("分组", "Group")))
        .child(
            div()
                .w(px(156.0))
                .child(t("状态 / 处理", "Status / action")),
        );

    let rows = div().flex().flex_col().children(
        preview
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| render_preview_row(theme, row, index, app.clone())),
    );

    let pending_groups = pending_groups(preview);
    let group_hint = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.0))
        .text_color(theme.secondary_text())
        .child(t("导入后加入分组", "Groups after import"))
        .children(pending_groups.iter().map(|group| {
            chip(
                theme,
                group.clone(),
                theme.primary_soft,
                theme.accent_text(),
            )
        }))
        .child(t(
            "· 显示在「连接」页左侧「连接分组」",
            "· shown in the connection list sidebar",
        ));

    let cancel_app = app.clone();
    let import_app = app.clone();
    let import_label = if crate::i18n::english() {
        format!("Import {} connection(s)", selected_count)
    } else {
        format!("导入 {} 个连接", selected_count)
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(title_block)
        .children(csv_template)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(t("分组方式", "Grouping")),
                )
                .child(group_buttons),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(11.5))
                .text_color(theme.secondary_text())
                .child(backup_switch)
                .child(t(
                    "导入前自动备份当前连接",
                    "Back up current connections before importing",
                ))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "备份至应用数据目录 backups/，可在结果页撤销",
                            "saved under app data backups/; undo from the result page",
                        )),
                ),
        )
        .child(group_hint)
        .child(
            div()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.surface)
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(header)
                .child(rows),
        )
        .children(preview.message.as_ref().map(|message| {
            div()
                .text_size(px(11.5))
                .text_color(theme.error_text())
                .child(message.clone())
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(format!(
                            "{} {} {}",
                            t("已选", "Selected"),
                            selected_count,
                            t("个连接", "connections")
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            compact_button("migration-preview-cancel", t("取消", "Cancel"))
                                .border_1()
                                .border_color(theme.line)
                                .on_click(move |_, _, cx| {
                                    let _ = cancel_app.update(cx, |app, cx| {
                                        app.migration_cancel_preview(cx);
                                    });
                                }),
                        )
                        .child(
                            compact_button("migration-import-run", import_label)
                                .primary()
                                .disabled(selected_count == 0)
                                .on_click(move |_, _, cx| {
                                    let _ = import_app.update(cx, |app, cx| {
                                        app.apply_migration_import(cx);
                                    });
                                }),
                        ),
                ),
        )
        .into_any_element()
}

fn render_preview_row(
    theme: &KunTheme,
    row: &MigrationRow,
    index: usize,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let invalid = row.kind == ImportRowKind::Invalid;
    let disabled =
        invalid || (row.kind == ImportRowKind::Duplicate && row.action == DuplicateAction::Skip);
    let check_app = app.clone();
    let checkbox = styled_checkbox(
        SharedString::from(format!("migration-row-check-{index}")),
        if row.selected && !disabled {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        },
        invalid || (row.kind == ImportRowKind::Duplicate && row.action == DuplicateAction::Skip),
        theme,
    )
    .on_change(move |_, _, _, cx| {
        let _ = check_app.update(cx, |app, cx| app.migration_toggle_row(index, cx));
    });

    let status: AnyElement = match row.kind {
        ImportRowKind::New => chip(
            theme,
            t("新增", "New"),
            theme.success_soft,
            theme.success_text(),
        ),
        ImportRowKind::Invalid => div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(chip(
                theme,
                t("无效", "Invalid"),
                theme.danger_soft,
                theme.error_text(),
            ))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.error_text())
                    .child(row.reason.clone().unwrap_or_default()),
            )
            .into_any_element(),
        ImportRowKind::Duplicate => {
            let mut actions = div().flex().items_center().gap(px(4.0));
            for (action, label, id) in [
                (DuplicateAction::Skip, t("跳过", "Skip"), "skip"),
                (
                    DuplicateAction::Overwrite,
                    t("覆盖", "Overwrite"),
                    "overwrite",
                ),
                (DuplicateAction::Copy, t("副本", "Copy"), "copy"),
            ] {
                let a = app.clone();
                actions = actions.child(
                    toggle_button(
                        SharedString::from(format!("migration-row-{index}-{id}")),
                        label,
                        row.action == action,
                        theme,
                    )
                    .on_click(move |_, _, cx| {
                        let _ = a.update(cx, |app, cx| {
                            app.migration_set_dup_action(index, action, cx);
                        });
                    }),
                );
            }
            let mut col = div().flex().flex_col().gap(px(3.0)).child(actions);
            if row.action == DuplicateAction::Overwrite {
                col = col.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.warning_text())
                        .child(row.diff.clone().unwrap_or_else(|| {
                            t("将用导入配置覆盖现有连接", "Overwrite existing connection")
                                .to_owned()
                        })),
                );
            } else if row.action == DuplicateAction::Copy {
                col = col.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "将新建一条副本，保留原连接",
                            "Add a copy and keep the original",
                        )),
                );
            }
            col.into_any_element()
        }
    };

    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(theme.line_soft)
        .text_size(px(12.0))
        .text_color(if disabled {
            theme.secondary_text()
        } else {
            theme.text
        })
        .child(div().w(px(22.0)).flex().justify_center().child(checkbox))
        .child(
            div()
                .flex_1()
                .min_w(px(110.0))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(row.name.clone()),
        )
        .child(
            div()
                .w(px(124.0))
                .truncate()
                .text_size(px(11.5))
                .child(if row.host.is_empty() {
                    "—".to_owned()
                } else {
                    format!("{}:{}", row.host, row.port)
                }),
        )
        .child(
            div()
                .w(px(68.0))
                .truncate()
                .text_size(px(11.5))
                .child(if row.user.is_empty() {
                    "—".to_owned()
                } else {
                    row.user.clone()
                }),
        )
        .child(
            div()
                .w(px(46.0))
                .text_size(px(11.5))
                .child(if row.auth.is_empty() {
                    "—".to_owned()
                } else {
                    row.auth.clone()
                }),
        )
        .child(
            div()
                .w(px(66.0))
                .truncate()
                .text_size(px(11.5))
                .child(if row.group.is_empty() {
                    "—".to_owned()
                } else {
                    row.group.clone()
                }),
        )
        .child(div().w(px(156.0)).child(status))
        .into_any_element()
}

fn pending_groups(preview: &MigrationPreview) -> Vec<String> {
    match preview.group_mode {
        ImportGroupMode::Single => vec![preview.source_name.clone()],
        ImportGroupMode::None => Vec::new(),
        ImportGroupMode::Keep => {
            let mut out = Vec::new();
            for row in preview.rows.iter().filter(|row| row.selected) {
                let group = row.group.trim();
                if group.is_empty() || group == "默认" {
                    continue;
                }
                if !out.iter().any(|existing| existing == group) {
                    out.push(group.to_owned());
                }
            }
            out
        }
    }
}

fn render_result(
    theme: &KunTheme,
    result: &MigrationResult,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let undo_app = app.clone();
    let done_app = app.clone();
    let view_app = app.clone();
    let title = if result.undone {
        t("已撤销本次导入", "Import undone").to_owned()
    } else if crate::i18n::english() {
        format!("Imported {} connection(s)", result.added)
    } else {
        format!("已导入 {} 个连接", result.added)
    };
    let mut body = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .p(px(20.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.line)
        .bg(theme.surface)
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::BOLD)
                .text_color(if result.undone {
                    theme.accent_text()
                } else {
                    theme.success_text()
                })
                .child(title),
        );
    if result.undone {
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(theme.secondary_text())
                .child(t(
                    "已恢复到导入前的连接配置。",
                    "Connections were restored to the state before import.",
                )),
        );
        if let Some(backup) = &result.backup_path {
            body = body.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.secondary_text())
                    .child(format!("{}: {}", t("备份", "Backup"), backup.display())),
            );
        }
    } else {
        let mut meta = vec![format!("{}: {}", t("来源", "Source"), result.source_name)];
        if result.skipped > 0 {
            meta.push(format!("{} {}", t("跳过", "skipped"), result.skipped));
        }
        if result.invalid > 0 {
            meta.push(format!("{} {}", t("无效项", "invalid"), result.invalid));
        }
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(theme.secondary_text())
                .child(meta.join(" · ")),
        );
        if !result.imported_names.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .justify_center()
                    .children(result.imported_names.iter().map(|name| {
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.line_soft)
                            .bg(theme.canvas)
                            .text_size(px(11.5))
                            .text_color(theme.secondary_text())
                            .child(name.clone())
                    })),
            );
        }
        if !result.groups.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.secondary_text())
                    .child(t("导入后的分组", "Groups after import"))
                    .children(result.groups.iter().map(|group| {
                        chip(
                            theme,
                            group.clone(),
                            theme.primary_soft,
                            theme.accent_text(),
                        )
                    }))
                    .child(t(
                        "· 在「连接」页左侧「连接分组」中查看",
                        "· visible in the connection list sidebar",
                    )),
            );
        }
        body = body.child(
            div()
                .text_size(px(12.0))
                .text_color(theme.secondary_text())
                .child(t(
                    "导入的连接待补充凭据，请在首次连接时填写密码或私钥口令。",
                    "Imported connections need credentials on first connect.",
                )),
        );
        if let Some(backup) = &result.backup_path {
            body = body.child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.secondary_text())
                    .child(format!(
                        "{}: {}",
                        t("导入前备份", "Backup"),
                        backup.display()
                    )),
            );
        }
    }
    let mut actions = div().flex().items_center().justify_center().gap(px(8.0));
    if !result.undone && result.backup_path.is_some() {
        actions = actions.child(
            compact_button("migration-undo", t("撤销本次导入", "Undo import"))
                .border_1()
                .border_color(theme.line)
                .on_click(move |_, _, cx| {
                    let _ = undo_app.update(cx, |app, cx| app.undo_migration_import(cx));
                }),
        );
    }
    if !result.undone {
        actions = actions.child(
            compact_button(
                "migration-view-connections",
                t("查看连接", "View connections"),
            )
            .border_1()
            .border_color(theme.line)
            .on_click(move |_, window, cx| {
                let _ = view_app.update(cx, |app, cx| {
                    app.migration_open_connections(window, cx);
                });
            }),
        );
    }
    actions = actions.child(
        compact_button("migration-done", t("完成", "Done"))
            .primary()
            .on_click(move |_, _, cx| {
                let _ = done_app.update(cx, |app, cx| app.dismiss_migration_result(cx));
            }),
    );
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(body)
        .child(actions)
        .into_any_element()
}

fn render_export_pane(
    theme: &KunTheme,
    info: &ConfigLoadResult,
    migration: &ConnectionMigrationUi,
    app: WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let fmt = migration.export_format;
    let formats = div()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(ExportFormat::ALL.into_iter().map(|format| {
            let a = app.clone();
            toggle_button(
                SharedString::from(format!("migration-format-{}", format.id())),
                format.label(),
                migration.export_format == format,
                theme,
            )
            .on_click(move |_, _, cx| {
                let _ = a.update(cx, |app, cx| {
                    app.set_migration_export_format(format, cx);
                });
            })
        }))
        .into_any_element();

    let tag_bg = if fmt.tag() == "完整" {
        theme.success_soft
    } else if fmt.tag() == "标准" {
        theme.primary_soft
    } else {
        theme.warning_soft
    };
    let tag_fg = if fmt.tag() == "完整" {
        theme.success_text()
    } else if fmt.tag() == "标准" {
        theme.accent_text()
    } else {
        theme.warning_text()
    };
    let detail = div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(theme.surface_strong)
        .border_1()
        .border_color(theme.line_soft)
        .child(
            div()
                .size(px(28.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .bg(theme.primary_soft)
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.accent_text())
                        .child(fmt.label().chars().next().unwrap_or('K').to_string()),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(fmt.label()),
                        )
                        .child(chip(theme, fmt.tag(), tag_bg, tag_fg)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.secondary_text())
                        .child(fmt.description()),
                )
                .children(fmt.loss_summary().map(|loss| {
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.warning_text())
                        .child(loss)
                })),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme.secondary_text())
                .child(fmt.output_kind()),
        );

    let mut groups: Vec<String> = Vec::new();
    for group in &info.state.connection_groups {
        let group = group.trim();
        if !group.is_empty() && !groups.iter().any(|g| g == group) {
            groups.push(group.to_owned());
        }
    }
    for conn in &info.state.connections {
        let group = conn.group.trim();
        if !group.is_empty() && !groups.iter().any(|g| g == group) {
            groups.push(group.to_owned());
        }
    }
    let current_scope = migration.export_scope.clone();
    let scope_group = current_scope.clone();
    let stats = kun_core::config::transfer::export_scope_stats(
        &info.state.connections,
        scope_group.as_deref(),
    );
    let all_stats = kun_core::config::transfer::export_scope_stats(&info.state.connections, None);
    let all_app = app.clone();
    let mut scope_buttons = div().flex().flex_wrap().gap(px(6.0)).child(
        toggle_button(
            "migration-scope-all",
            format!(
                "{} ({})",
                t("全部连接", "All connections"),
                all_stats.connections
            ),
            current_scope.is_none(),
            theme,
        )
        .on_click(move |_, _, cx| {
            let _ = all_app.update(cx, |app, cx| app.set_migration_export_scope(None, cx));
        }),
    );
    for group in &groups {
        let a = app.clone();
        let group_name = group.clone();
        let is_selected = current_scope.as_deref() == Some(group.as_str());
        let count = kun_core::config::transfer::export_scope_stats(
            &info.state.connections,
            Some(group.as_str()),
        )
        .connections;
        scope_buttons = scope_buttons.child(
            toggle_button(
                SharedString::from(format!("migration-scope-{group}")),
                format!("{group} ({count})"),
                is_selected,
                theme,
            )
            .on_click(move |_, _, cx| {
                let name = group_name.clone();
                let _ = a.update(cx, |app, cx| {
                    app.set_migration_export_scope(Some(name), cx);
                });
            }),
        );
    }
    let summary_text = if crate::i18n::english() {
        let mut parts = vec![format!("{} connections", stats.connections)];
        if stats.groups > 0 {
            parts.push(format!("{} groups", stats.groups));
        }
        if stats.jumps > 0 {
            parts.push(format!("{} jump links", stats.jumps));
        }
        format!("Will export {}", parts.join(" · "))
    } else {
        let mut parts = vec![format!("{} 条连接", stats.connections)];
        if stats.groups > 0 {
            parts.push(format!("{} 个分组", stats.groups));
        }
        if stats.jumps > 0 {
            parts.push(format!("{} 条跳板关系", stats.jumps));
        }
        format!("将导出 {}", parts.join(" · "))
    };
    let summary = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(theme.line_soft)
        .bg(theme.surface_strong)
        .text_size(px(11.5))
        .text_color(theme.secondary_text())
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(summary_text),
        )
        .children(
            fmt.loss_summary()
                .map(|loss| div().text_color(theme.warning_text()).child(loss)),
        );

    let picker_app = app.clone();
    let export_app = app.clone();
    let path_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(32.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.surface)
                .text_size(px(12.0))
                .text_color(theme.text)
                .child(div().truncate().child(migration.export_path.clone())),
        )
        .child(
            compact_button("migration-export-path", t("选择位置…", "Choose location…"))
                .border_1()
                .border_color(theme.line)
                .on_click(move |_, window, cx| {
                    let _ = picker_app.update(cx, |app, cx| {
                        app.pick_migration_export_path(window, cx);
                    });
                }),
        )
        .child(
            compact_button("migration-export-run", t("导出", "Export"))
                .primary()
                .on_click(move |_, _, cx| {
                    let _ = export_app.update(cx, |app, cx| app.run_migration_export(cx));
                }),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.line)
                .bg(theme.surface)
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.secondary_text())
                        .child(t(
                            "选择格式导出连接。将生成新的文件或目录，不会修改其他软件的现有配置，也不包含密码、私钥口令和本机状态。",
                            "Choose a format to export. A new file or folder is created; other apps' configs are not modified and no credentials are included.",
                        )),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(t("导出格式", "Export format")),
                )
                .child(formats)
                .child(detail)
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(t("导出范围", "Scope")),
                )
                .child(scope_buttons)
                .child(summary)
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.secondary_text())
                        .child(t("保存到", "Save to")),
                )
                .child(path_row)
                .children(migration.export_feedback.as_deref().map(|(ok, message)| {
                    message_banner(theme, *ok, message)
                })),
        )
        .into_any_element()
}
