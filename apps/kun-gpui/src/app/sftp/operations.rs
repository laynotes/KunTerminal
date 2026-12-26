use std::path::PathBuf;
use std::sync::Arc;

use crate::feedback::{FormError, Timed};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, FocusHandle, Window};
use kun_core::CoreError;
use kun_core::sftp::{
    DeletePlan, RemotePath, create_local_dir, delete_local, preview_local_delete, rename_local,
};

use super::{
    BrowsePath, KunTerminalApp, RemoteClient, SftpAction, Side, TransferFile, TransferSource,
};

#[derive(Clone)]
pub(crate) enum FileOperation {
    Create(TransferSource),
    Rename(TransferFile),
    Delete(Arc<[TransferFile]>),
}

impl FileOperation {
    fn side(&self) -> Side {
        match self {
            Self::Create(path) => path.side(),
            Self::Rename(file) => file.source.side(),
            Self::Delete(files) => files[0].source.side(),
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Create(_) => crate::i18n::tr("新建目录"),
            Self::Rename(_) => crate::i18n::tr("重命名"),
            Self::Delete(_) => crate::i18n::tr("确认删除"),
        }
    }
}

enum DeletePreview {
    Local(DeletePlan<PathBuf>),
    Remote(DeletePlan<RemotePath>),
}

impl DeletePreview {
    fn summary(&self) -> (usize, u64) {
        match self {
            Self::Local(plan) => (plan.len(), plan.bytes),
            Self::Remote(plan) => (plan.len(), plan.bytes),
        }
    }
}

pub(crate) struct FileOperationDialog {
    pub operation: FileOperation,
    pub input: Option<Entity<InputState>>,
    pub focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    preview: Option<DeletePreview>,
    pub preview_loading: bool,
    pub busy: bool,
    pub error: Option<FormError>,
}

impl FileOperationDialog {
    pub fn preview(&self) -> Option<(usize, u64)> {
        self.preview.as_ref().map(DeletePreview::summary)
    }

    pub fn can_cancel(&self) -> bool {
        !self.busy || self.preview_loading
    }
}

impl KunTerminalApp {
    pub(super) fn preview_selected_deletion(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self
            .sftp
            .pane(side)
            .files
            .selected_files(|path| TransferSource::new(side, path.clone()));
        self.open_file_operation(FileOperation::Delete(files.into()), window, cx);
    }

    pub(super) fn open_file_operation(
        &mut self,
        operation: FileOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(&operation, FileOperation::Delete(files) if files.is_empty())
            || !self.sftp.can_manage_files(operation.side())
        {
            return;
        }
        let return_focus = window.focused(cx);
        let focus = cx.focus_handle();
        let input = match &operation {
            FileOperation::Create(_) => Some(String::new()),
            FileOperation::Rename(file) => Some(file.name.clone()),
            FileOperation::Delete(_) => None,
        }
        .map(|value| {
            let input = cx.new(|cx| InputState::new(window, cx));
            crate::i18n::placeholder(&input, "文件或目录名", window, cx);
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.select_all(window, cx);
            });
            cx.subscribe_in(&input, window, |app, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => app.confirm_file_operation(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
            cx.focus_view(&input, window);
            input
        });
        if input.is_none() {
            window.focus(&focus, cx);
        }
        self.sftp.file_operation = Some(FileOperationDialog {
            operation: operation.clone(),
            input,
            focus,
            return_focus,
            preview: None,
            preview_loading: false,
            busy: false,
            error: None,
        });
        if let FileOperation::Delete(files) = operation {
            self.load_delete_preview(files, window, cx);
        }
        cx.notify();
    }

    fn load_delete_preview(
        &mut self,
        files: Arc<[TransferFile]>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = self
            .sftp
            .file_operation
            .as_mut()
            .expect("a deletion dialog is open");
        dialog.busy = true;
        dialog.preview_loading = true;
        let dialog_focus = dialog.focus.clone();
        let remote = self.sftp.pane(files[0].source.side).client();
        let work = cx.background_spawn(async move {
            match &files[0].source.path {
                BrowsePath::Local(_) => {
                    let paths: Vec<_> = files
                        .iter()
                        .filter_map(|file| match &file.source.path {
                            BrowsePath::Local(path) => Some(path.clone()),
                            _ => None,
                        })
                        .collect();
                    preview_local_delete(&paths).map(DeletePreview::Local)
                }
                BrowsePath::Remote(_) => {
                    let paths: Vec<_> = files
                        .iter()
                        .filter_map(|file| match &file.source.path {
                            BrowsePath::Remote(path) => Some(path.clone()),
                            _ => None,
                        })
                        .collect();
                    match remote.as_deref().ok_or_else(super::no_remote)? {
                        RemoteClient::Sftp(client) => client.preview_delete(&paths),
                        RemoteClient::Ftp(client) => client.preview_delete(&paths),
                    }
                    .map(DeletePreview::Remote)
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, _, cx| {
                if let Some(dialog) = app
                    .sftp
                    .file_operation
                    .as_mut()
                    .filter(|dialog| dialog.focus == dialog_focus)
                {
                    dialog.busy = false;
                    dialog.preview_loading = false;
                    match result {
                        Ok(preview) => dialog.preview = Some(preview),
                        Err(err) => dialog.error = Some(FormError::Validation(err.to_string())),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn confirm_file_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.sftp.file_operation.as_ref() else {
            return;
        };
        if dialog.busy || (dialog.input.is_none() && dialog.preview.is_none()) {
            return;
        }
        let name = dialog
            .input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        if dialog.input.is_some() && name.trim().is_empty() {
            return;
        }
        let operation = dialog.operation.clone();
        let side = operation.side();
        let remote = self.sftp.pane(side).client();
        let dialog = self
            .sftp
            .file_operation
            .as_mut()
            .expect("operation still open");
        let preview = dialog.preview.take();
        dialog.busy = true;
        dialog.error = None;
        enum Completed {
            Created,
            Renamed,
            Deleted(usize),
        }
        let work = cx.background_spawn(async move {
            let remote = || remote.as_deref().ok_or_else(super::no_remote);
            match operation {
                FileOperation::Create(source) => match source.path {
                    BrowsePath::Local(path) => create_local_dir(&path, &name),
                    BrowsePath::Remote(path) => match remote()? {
                        RemoteClient::Sftp(client) => client.create_remote_dir(&path, &name),
                        RemoteClient::Ftp(client) => client.create_dir(&path, &name),
                    },
                }
                .map(|()| Completed::Created),
                FileOperation::Rename(file) => match file.source.path {
                    BrowsePath::Local(path) => rename_local(&path, &name),
                    BrowsePath::Remote(path) => match remote()? {
                        RemoteClient::Sftp(client) => client.rename(&path, &name),
                        RemoteClient::Ftp(client) => client.rename(&path, &name),
                    },
                }
                .map(|()| Completed::Renamed),
                FileOperation::Delete(_) => match preview {
                    Some(DeletePreview::Local(plan)) => delete_local(plan),
                    Some(DeletePreview::Remote(plan)) => match remote()? {
                        RemoteClient::Sftp(client) => client.delete(plan),
                        RemoteClient::Ftp(client) => client.delete(plan),
                    },
                    None => return Err(CoreError::Internal("删除预览已失效".into())),
                }
                .map(Completed::Deleted),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |app, window, cx| {
                let Some(dialog) = app.sftp.file_operation.as_mut() else {
                    return;
                };
                dialog.busy = false;
                match result {
                    Ok(result) => {
                        let message = match result {
                            Completed::Created => "已创建目录".into(),
                            Completed::Renamed => "已重命名".into(),
                            Completed::Deleted(count) => crate::i18n::Message::Deleted(count),
                        };
                        app.cancel_file_operation(window, cx);
                        use gpui_kit::component::WindowExt;
                        window.push_notification(
                            crate::views::controls::notice_notification(message.text(), cx),
                            cx,
                        );
                    }
                    Err(err) => {
                        // Delete cannot proceed without a valid preview. Keep the
                        // reason visible for as long as that action is disabled.
                        dialog.error = Some(if dialog.input.is_none() {
                            FormError::Validation(err.to_string())
                        } else {
                            FormError::Operation(Timed::new(err.to_string(), cx, |app| {
                                if let Some(dialog) = &mut app.sftp.file_operation {
                                    dialog.error = None;
                                }
                            }))
                        });
                    }
                }
                app.handle_sftp_action(SftpAction::Refresh(side), window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cancel_file_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .sftp
            .file_operation
            .as_ref()
            .is_some_and(|dialog| !dialog.can_cancel())
        {
            return;
        }
        if let Some(dialog) = self.sftp.file_operation.take()
            && let Some(focus) = dialog.return_focus
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
}
