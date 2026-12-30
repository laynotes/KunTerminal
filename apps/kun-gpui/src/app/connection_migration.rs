//! Settings › 连接迁移 state and actions: third-party connection import/export.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{AppContext, Context, PathPromptOptions, Window};
use kun_core::config::transfer::{self, ExportFormat, ImportSourceKind};
use kun_proto::{Connection, JumpHostMode};

use super::{KunTerminalApp, MainTab};
use crate::feedback::Timed;
use crate::views::settings::SettingsTab;

const MIGRATION_FEEDBACK_DURATION: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MigrationPane {
    Import,
    Export,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportGroupMode {
    Keep,
    Single,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DuplicateAction {
    Skip,
    Overwrite,
    Copy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportRowKind {
    New,
    Duplicate,
    Invalid,
}

pub(crate) struct MigrationSource {
    pub kind: ImportSourceKind,
    pub path: Option<PathBuf>,
    pub connection_count: usize,
}

pub(crate) struct MigrationRow {
    pub name: String,
    pub host: String,
    pub port: i32,
    pub user: String,
    pub auth: String,
    pub group: String,
    pub kind: ImportRowKind,
    pub action: DuplicateAction,
    pub selected: bool,
    pub reason: Option<String>,
    pub connection: Option<Connection>,
    pub existing_id: Option<String>,
    pub diff: Option<String>,
}

pub(crate) struct MigrationPreview {
    pub source_name: String,
    pub source_path: PathBuf,
    pub is_csv: bool,
    pub rows: Vec<MigrationRow>,
    pub group_mode: ImportGroupMode,
    pub backup: bool,
    pub message: Option<String>,
}

pub(crate) struct MigrationResult {
    pub source_name: String,
    pub added: usize,
    pub skipped: usize,
    pub invalid: usize,
    pub groups: Vec<String>,
    pub backup_path: Option<PathBuf>,
    pub imported_names: Vec<String>,
    pub undone: bool,
}

pub(crate) struct ConnectionMigrationUi {
    pub pane: MigrationPane,
    pub sources: Vec<MigrationSource>,
    detecting: bool,
    pub preview: Option<MigrationPreview>,
    pub result: Option<MigrationResult>,
    pub message: Option<Timed<(bool, String)>>,
    pub export_format: ExportFormat,
    pub export_scope: Option<String>,
    pub export_path: String,
    pub export_feedback: Option<Timed<(bool, String)>>,
}

impl Default for ConnectionMigrationUi {
    fn default() -> Self {
        Self {
            pane: MigrationPane::Import,
            sources: Vec::new(),
            detecting: false,
            preview: None,
            result: None,
            message: None,
            export_format: ExportFormat::KunTerminal,
            export_scope: None,
            export_path: transfer::default_export_path(ExportFormat::KunTerminal)
                .display()
                .to_string(),
            export_feedback: None,
        }
    }
}

fn connection_key(conn: &Connection) -> (String, i32, String) {
    (
        conn.host.trim().to_lowercase(),
        conn.port,
        conn.username.trim().to_lowercase(),
    )
}

fn auth_label(conn: &Connection) -> String {
    if conn.auth_type.trim().eq_ignore_ascii_case("key") {
        crate::i18n::tr("私钥").to_owned()
    } else {
        crate::i18n::tr("密码").to_owned()
    }
}

fn needs_credentials(conn: &Connection) -> bool {
    if conn.auth_type.trim().eq_ignore_ascii_case("key") {
        conn.private_key_path.trim().is_empty()
    } else {
        conn.password.trim().is_empty()
    }
}

fn remap_jump_host(
    conn: &mut Connection,
    id_map: &HashMap<String, String>,
    selected_ids: &HashSet<String>,
    existing_ids: &HashSet<String>,
) {
    if conn.jump_mode != JumpHostMode::Custom || conn.jump_host_id.is_empty() {
        return;
    }
    if let Some(mapped) = id_map.get(&conn.jump_host_id) {
        conn.jump_host_id = mapped.clone();
    } else if !selected_ids.contains(&conn.jump_host_id)
        && !existing_ids.contains(&conn.jump_host_id)
    {
        conn.jump_mode = JumpHostMode::Direct;
        conn.jump_host_id.clear();
    }
}

fn merge_overwrite(
    existing: &Connection,
    conn: &Connection,
    group: String,
    group_label: &str,
) -> Connection {
    let mut merged = existing.clone();
    merged.name = conn.name.clone();
    merged.host = conn.host.clone();
    merged.port = conn.port;
    merged.username = conn.username.clone();
    merged.group = group;
    merged.protocol = conn.protocol.clone();
    merged.os_type = if conn.os_type.trim().is_empty() {
        merged.os_type
    } else {
        conn.os_type.clone()
    };
    merged.jump_mode = conn.jump_mode;
    merged.jump_host_id = conn.jump_host_id.clone();
    if conn.auth_type.eq_ignore_ascii_case("key") {
        merged.auth_type = "key".into();
        if !conn.private_key_path.trim().is_empty() {
            merged.private_key_path = conn.private_key_path.clone();
            merged.private_key_name.clear();
        }
    } else {
        merged.auth_type = "password".into();
    }
    merged.needs_credentials = needs_credentials(&merged);
    merged.imported_from = group_label.to_owned();
    merged
}

impl KunTerminalApp {
    pub(crate) fn open_connection_migration(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_tab = SettingsTab::Migration;
        self.connection_migration.pane = MigrationPane::Import;
        self.refresh_migration_sources(cx);
        self.switch_tab(MainTab::Settings, window, cx);
    }

    pub(crate) fn refresh_migration_sources(&mut self, cx: &mut Context<Self>) {
        if self.connection_migration.detecting {
            return;
        }
        self.connection_migration.detecting = true;
        let work = cx.background_spawn(async move { transfer::detect_import_sources() });
        cx.spawn(async move |this, cx| {
            let sources = work.await;
            let _ = this.update(cx, |app, cx| {
                app.connection_migration.detecting = false;
                app.connection_migration.sources = sources
                    .into_iter()
                    .map(|source| MigrationSource {
                        kind: source.kind,
                        path: source.path,
                        connection_count: source.connection_count,
                    })
                    .collect();
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_migration_pane(&mut self, pane: MigrationPane, cx: &mut Context<Self>) {
        self.connection_migration.pane = pane;
        cx.notify();
    }

    pub(crate) fn open_migration_source(
        &mut self,
        kind: ImportSourceKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self
            .connection_migration
            .sources
            .iter()
            .find(|source| source.kind == kind && source.path.is_some())
            .and_then(|source| source.path.clone())
        {
            self.begin_migration_import(Some(kind), path, cx);
        } else {
            self.pick_migration_import_path(Some(kind), window, cx);
        }
    }

    pub(crate) fn pick_migration_import_path(
        &mut self,
        kind: Option<ImportSourceKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(crate::i18n::tr("选择要导入的会话文件或目录").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |app, _window, cx| {
                app.begin_migration_import(kind, path, cx);
            });
        })
        .detach();
    }

    pub(crate) fn begin_migration_import(
        &mut self,
        kind: Option<ImportSourceKind>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let source_name = kind
            .map(|kind| kind.label().to_owned())
            .or_else(|| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| crate::i18n::tr("文件导入").to_owned());
        let import = match transfer::import_connections_from_path(&path) {
            Ok(import) => import,
            Err(error) => {
                self.connection_migration.preview = None;
                self.connection_migration.result = None;
                self.migration_feedback(false, error.to_string(), cx);
                return;
            }
        };
        let existing: HashMap<(String, i32, String), &Connection> = self
            .config_info
            .state
            .connections
            .iter()
            .map(|conn| (connection_key(conn), conn))
            .collect();
        let mut rows = Vec::new();
        for conn in &import.connections {
            let duplicate = existing.get(&connection_key(conn)).copied();
            let diff = duplicate.and_then(|existing| {
                let mut parts = Vec::new();
                if existing.group.trim() != conn.group.trim() {
                    parts.push(if existing.group.trim().is_empty() {
                        format!("{} → {}", crate::i18n::tr("默认"), conn.group.trim())
                    } else if conn.group.trim().is_empty() {
                        format!("{} → {}", existing.group.trim(), crate::i18n::tr("默认"))
                    } else {
                        format!("{} → {}", existing.group.trim(), conn.group.trim())
                    });
                }
                if !parts.is_empty() {
                    Some(format!(
                        "{}：{}",
                        crate::i18n::tr("将更新分组"),
                        parts.join("；")
                    ))
                } else {
                    None
                }
            });
            rows.push(MigrationRow {
                name: conn.name.clone(),
                host: conn.host.clone(),
                port: conn.port,
                user: conn.username.clone(),
                auth: auth_label(conn),
                group: conn.group.clone(),
                kind: if duplicate.is_some() {
                    ImportRowKind::Duplicate
                } else {
                    ImportRowKind::New
                },
                action: DuplicateAction::Skip,
                selected: duplicate.is_none(),
                reason: None,
                connection: Some(conn.clone()),
                existing_id: duplicate.map(|conn| conn.id.clone()),
                diff,
            });
        }
        for issue in &import.issues {
            rows.push(MigrationRow {
                name: issue.name.clone(),
                host: String::new(),
                port: 0,
                user: String::new(),
                auth: String::new(),
                group: String::new(),
                kind: ImportRowKind::Invalid,
                action: DuplicateAction::Skip,
                selected: false,
                reason: Some(issue.reason.clone()),
                connection: None,
                existing_id: None,
                diff: None,
            });
        }
        let is_csv = kind == Some(ImportSourceKind::Csv)
            || path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("xlsx")
                });
        self.connection_migration.preview = Some(MigrationPreview {
            source_name,
            source_path: path,
            is_csv,
            rows,
            group_mode: ImportGroupMode::Keep,
            backup: true,
            message: None,
        });
        self.connection_migration.result = None;
        self.connection_migration.message = None;
        cx.notify();
    }

    pub(crate) fn migration_toggle_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.connection_migration.preview else {
            return;
        };
        let Some(row) = preview.rows.get_mut(index) else {
            return;
        };
        if row.kind == ImportRowKind::Invalid {
            return;
        }
        if row.kind == ImportRowKind::Duplicate && row.action == DuplicateAction::Skip {
            return;
        }
        row.selected = !row.selected;
        cx.notify();
    }

    pub(crate) fn migration_select_all(&mut self, checked: bool, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.connection_migration.preview else {
            return;
        };
        for row in &mut preview.rows {
            let selectable = row.kind == ImportRowKind::New
                || (row.kind == ImportRowKind::Duplicate && row.action != DuplicateAction::Skip);
            if selectable {
                row.selected = checked;
            }
        }
        cx.notify();
    }

    pub(crate) fn migration_open_connections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_ui.filter = super::connections::ConnectionFilter::RecentImported;
        self.switch_tab(MainTab::Connections, window, cx);
    }

    pub(crate) fn migration_set_dup_action(
        &mut self,
        index: usize,
        action: DuplicateAction,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = &mut self.connection_migration.preview else {
            return;
        };
        let Some(row) = preview.rows.get_mut(index) else {
            return;
        };
        if row.kind != ImportRowKind::Duplicate {
            return;
        }
        row.action = action;
        row.selected = action != DuplicateAction::Skip;
        cx.notify();
    }

    pub(crate) fn migration_set_group_mode(
        &mut self,
        mode: ImportGroupMode,
        cx: &mut Context<Self>,
    ) {
        if let Some(preview) = &mut self.connection_migration.preview {
            preview.group_mode = mode;
            cx.notify();
        }
    }

    pub(crate) fn migration_toggle_backup(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(preview) = &mut self.connection_migration.preview {
            preview.backup = enabled;
            cx.notify();
        }
    }

    fn migration_feedback(&mut self, ok: bool, message: String, cx: &mut Context<Self>) {
        self.connection_migration.message = Some(Timed::with_duration(
            (ok, message), MIGRATION_FEEDBACK_DURATION, cx,
            |app| app.connection_migration.message = None,
        ));
        cx.notify();
    }

    pub(crate) fn download_migration_template(&mut self, cx: &mut Context<Self>) {
        match transfer::write_connections_template() {
            Ok(path) => {
                let message = if crate::i18n::english() {
                    format!("CSV template saved to {}", path.display())
                } else {
                    format!("CSV 导入模板已保存到 {}", path.display())
                };
                self.migration_feedback(true, message, cx);
            }
            Err(error) => {
                self.migration_feedback(false, error.to_string(), cx);
            }
        }
    }

    pub(crate) fn migration_cancel_preview(&mut self, cx: &mut Context<Self>) {
        self.connection_migration.preview = None;
        self.connection_migration.message = None;
        cx.notify();
    }

    pub(crate) fn apply_migration_import(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.connection_migration.preview.take() else {
            return;
        };
        let backup_path = if preview.backup {
            match self.config_store.backup_connections() {
                Ok(path) => path,
                Err(error) => {
                    self.connection_migration.preview = Some(preview);
                    self.migration_feedback(false, error.to_string(), cx);
                    return;
                }
            }
        } else {
            None
        };

        let existing_by_id: HashMap<String, Connection> = self
            .config_info
            .state
            .connections
            .iter()
            .cloned()
            .map(|conn| (conn.id.clone(), conn))
            .collect();
        let mut id_map: HashMap<String, String> = HashMap::new();
        let selected_ids: HashSet<String> = preview
            .rows
            .iter()
            .filter(|row| row.selected)
            .filter_map(|row| row.connection.as_ref().map(|conn| conn.id.clone()))
            .collect();
        for row in preview.rows.iter().filter(|row| {
            row.kind == ImportRowKind::Duplicate && row.action != DuplicateAction::Copy
        }) {
            if let (Some(conn), Some(existing_id)) = (&row.connection, &row.existing_id) {
                id_map.insert(conn.id.clone(), existing_id.clone());
            }
        }
        let existing_ids: HashSet<String> = existing_by_id.keys().cloned().collect();
        let group_label = preview.source_name.clone();
        let mut added = 0usize;
        let mut skipped = 0usize;
        let mut invalid = 0usize;
        let mut failed = 0usize;
        let mut imported_names = Vec::new();
        let mut created_groups: Vec<String> = Vec::new();
        let mut touched_groups: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        for row in &preview.rows {
            if row.kind == ImportRowKind::Invalid {
                invalid += 1;
                continue;
            }
            if !row.selected {
                if row.kind == ImportRowKind::Duplicate {
                    skipped += 1;
                }
                continue;
            }
            let Some(mut conn) = row.connection.clone() else {
                continue;
            };
            let group = match preview.group_mode {
                ImportGroupMode::Keep => conn.group.trim().to_owned(),
                ImportGroupMode::Single => group_label.clone(),
                ImportGroupMode::None => String::new(),
            };
            conn.group = group.clone();
            if !group.is_empty() && !touched_groups.contains(&group) {
                touched_groups.push(group.clone());
            }
            remap_jump_host(&mut conn, &id_map, &selected_ids, &existing_ids);
            match row.kind {
                ImportRowKind::Invalid => {}
                ImportRowKind::Duplicate if row.action == DuplicateAction::Overwrite => {
                    let Some(existing) = row
                        .existing_id
                        .as_ref()
                        .and_then(|id| existing_by_id.get(id))
                    else {
                        failed += 1;
                        continue;
                    };
                    let merged = merge_overwrite(existing, &conn, group, &group_label);
                    match self.config_store.save_connection(merged) {
                        Ok(saved) => {
                            if let Some(slot) = self
                                .config_info
                                .state
                                .connections
                                .iter_mut()
                                .find(|item| item.id == saved.id)
                            {
                                *slot = saved;
                            }
                            added += 1;
                            imported_names.push(conn.name.clone());
                        }
                        Err(error) => {
                            failed += 1;
                            if errors.len() < 3 {
                                errors.push(format!("{}: {error}", conn.name));
                            }
                        }
                    }
                }
                ImportRowKind::Duplicate | ImportRowKind::New => {
                    if row.kind == ImportRowKind::Duplicate && row.action == DuplicateAction::Skip {
                        skipped += 1;
                        continue;
                    }
                    conn.needs_credentials = needs_credentials(&conn);
                    conn.imported_from = group_label.clone();
                    match self.config_store.save_connection(conn.clone()) {
                        Ok(saved) => {
                            self.config_info.state.connections.push(saved);
                            added += 1;
                            imported_names.push(conn.name.clone());
                        }
                        Err(error) => {
                            failed += 1;
                            if errors.len() < 3 {
                                errors.push(format!("{}: {error}", conn.name));
                            }
                        }
                    }
                }
            }
        }

        for group in &touched_groups {
            if self
                .config_info
                .state
                .connection_groups
                .iter()
                .any(|existing| existing.trim() == group)
            {
                continue;
            }
            if let Ok(groups) = self.config_store.add_connection_group(group) {
                self.config_info.state.connection_groups = groups;
                created_groups.push(group.clone());
            }
        }

        self.refresh_mcp_connections(cx);
        let mut message = if crate::i18n::english() {
            format!("Imported {added} connection(s).")
        } else {
            format!("已导入 {added} 个连接。")
        };
        if skipped > 0 {
            message.push_str(&if crate::i18n::english() {
                format!(" Skipped {skipped} duplicate(s).")
            } else {
                format!("跳过 {skipped} 个重复项。")
            });
        }
        if invalid > 0 {
            message.push_str(&if crate::i18n::english() {
                format!(" {invalid} invalid item(s) ignored.")
            } else {
                format!("{invalid} 个无效项未导入。")
            });
        }
        if failed > 0 {
            message.push_str(&if crate::i18n::english() {
                format!(" Failed to save {failed} connection(s).")
            } else {
                format!("{failed} 个连接保存失败。")
            });
        }
        if !errors.is_empty() {
            message.push(' ');
            message.push_str(&errors.join("; "));
        }
        if added == 0 && failed == 0 {
            self.migration_feedback(false, message, cx);
            return;
        }
        self.connection_migration.result = Some(MigrationResult {
            source_name: preview.source_name,
            added,
            skipped,
            invalid,
            groups: created_groups,
            backup_path,
            imported_names,
            undone: false,
        });
        self.migration_feedback(failed == 0, message, cx);
    }

    pub(crate) fn undo_migration_import(&mut self, cx: &mut Context<Self>) {
        let Some(result) = &mut self.connection_migration.result else {
            return;
        };
        if result.undone {
            return;
        }
        let Some(backup) = result.backup_path.clone() else {
            self.migration_feedback(false, crate::i18n::tr("本次导入没有可用的备份，无法撤销。").to_owned(), cx);
            return;
        };
        match self.config_store.restore_connections_backup(&backup) {
            Ok(()) => {
                result.undone = true;
                self.refresh_mcp_connections(cx);
                self.migration_feedback(true, crate::i18n::tr("已撤销本次导入，并恢复到导入前的连接配置。").to_owned(), cx);
            }
            Err(error) => {
                self.migration_feedback(false, error.to_string(), cx);
            }
        }
    }

    pub(crate) fn dismiss_migration_result(&mut self, cx: &mut Context<Self>) {
        self.connection_migration.result = None;
        self.connection_migration.message = None;
        cx.notify();
    }

    pub(crate) fn set_migration_export_format(
        &mut self,
        format: ExportFormat,
        cx: &mut Context<Self>,
    ) {
        self.connection_migration.export_format = format;
        self.connection_migration.export_path =
            transfer::default_export_path(format).display().to_string();
        self.connection_migration.export_feedback = None;
        cx.notify();
    }

    pub(crate) fn set_migration_export_scope(
        &mut self,
        scope: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.connection_migration.export_scope = scope;
        self.connection_migration.export_feedback = None;
        cx.notify();
    }

    pub(crate) fn pick_migration_export_path(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let format = self.connection_migration.export_format;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(crate::i18n::tr("选择导出位置").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selection.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |app, _window, cx| {
                app.connection_migration.export_path =
                    dir.join(format.relative_name()).display().to_string();
                app.connection_migration.export_feedback = None;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn run_migration_export(&mut self, cx: &mut Context<Self>) {
        let format = self.connection_migration.export_format;
        let path = PathBuf::from(self.connection_migration.export_path.trim());
        let scope = self.connection_migration.export_scope.clone();
        let result = transfer::export_connections_as(
            format,
            &path,
            &self.config_info.state.connections,
            &self.config_info.state.connection_groups,
            scope.as_deref(),
        );
        let feedback = match result {
            Ok(count) => {
                let message = if crate::i18n::english() {
                    format!("Exported {count} connection(s) to {}", path.display())
                } else {
                    format!("已导出 {count} 个连接 → {}", path.display())
                };
                (true, message)
            }
            Err(error) => (false, error.to_string()),
        };
        self.connection_migration.export_feedback = Some(Timed::with_duration(
            feedback, MIGRATION_FEEDBACK_DURATION, cx,
            |app| app.connection_migration.export_feedback = None,
        ));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_proto::{Connection, JumpHostMode};

    #[test]
    fn overwrite_recomputes_credentials_from_merged_connection() {
        let existing = Connection {
            id: "old".into(),
            auth_type: "password".into(),
            password: "saved-secret".into(),
            needs_credentials: true,
            ..Default::default()
        };
        let incoming = Connection {
            id: "new".into(),
            name: "Web".into(),
            host: "web.example".into(),
            username: "ops".into(),
            auth_type: "password".into(),
            ..Default::default()
        };
        let merged = merge_overwrite(&existing, &incoming, "prod".into(), "Xshell");
        assert_eq!(merged.password, "saved-secret");
        assert!(!merged.needs_credentials);

        let keyed = Connection {
            auth_type: "key".into(),
            private_key_path: "~/.ssh/id_ed25519".into(),
            needs_credentials: true,
            ..Default::default()
        };
        let merged = merge_overwrite(&existing, &keyed, "prod".into(), "Xshell");
        assert_eq!(merged.auth_type, "key");
        assert!(!merged.needs_credentials);
    }

    #[test]
    fn jump_host_remap_handles_overwrite_and_copy() {
        let id_map = HashMap::from([("imported-a".to_owned(), "existing-a".to_owned())]);
        let selected_ids = HashSet::from(["imported-b".to_owned()]);
        let existing_ids = HashSet::from(["existing-a".to_owned()]);
        let mut conn = Connection {
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "imported-a".into(),
            ..Default::default()
        };
        remap_jump_host(&mut conn, &id_map, &selected_ids, &existing_ids);
        assert_eq!(conn.jump_host_id, "existing-a");

        let mut copy = Connection {
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "imported-b".into(),
            ..Default::default()
        };
        remap_jump_host(&mut copy, &id_map, &selected_ids, &existing_ids);
        assert_eq!(copy.jump_mode, JumpHostMode::Custom);
        assert_eq!(copy.jump_host_id, "imported-b");

        let mut missing = Connection {
            jump_mode: JumpHostMode::Custom,
            jump_host_id: "gone".into(),
            ..Default::default()
        };
        remap_jump_host(&mut missing, &id_map, &selected_ids, &existing_ids);
        assert_eq!(missing.jump_mode, JumpHostMode::Direct);
        assert!(missing.jump_host_id.is_empty());
    }
}
