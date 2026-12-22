use std::time::Duration;

use kun_core::sftp::{TransferReceipt, copy_between};

use super::*;

const COMPLETED_TRANSFER_DURATION: Duration = Duration::from_secs(10);

impl TransferStatus {
    fn done(id: Uuid, name: String, cx: &mut Context<KunTerminalApp>) -> Self {
        // Manual clearing drops the row and cancels its timer.
        let timer = cx.background_executor().timer(COMPLETED_TRANSFER_DURATION);
        let expiry = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |app, cx| {
                let finished = &mut app.sftp.finished;
                if let Some(index) = finished.iter().position(|item| item.job.id == id) {
                    finished.remove(index);
                    if app.current_tab == MainTab::Sftp {
                        cx.notify();
                    }
                }
            });
        });
        Self::Done {
            name,
            _expiry: expiry,
        }
    }
}

impl KunTerminalApp {
    pub(super) fn enqueue_sftp_files(
        &mut self,
        side: Side,
        files: impl IntoIterator<Item = TransferFile>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let target = TransferSource::new(side, self.sftp.pane(side).path());
        let target_remote = self.sftp.pane(side).remote.clone();
        for file in files {
            let source_remote = self.sftp.pane(file.source.side).remote.clone();
            self.sftp
                .pane_mut(file.source.side)
                .files
                .select(file.source.path.clone(), false);
            let include_hidden =
                matches!(file.source.path, BrowsePath::Remote(_)) || self.sftp.show_hidden;
            self.sftp.queued.push_back(TransferJob {
                id: Uuid::new_v4(),
                file,
                target: target.clone(),
                source_remote,
                target_remote: target_remote.clone(),
                options: TransferOptions {
                    conflict: ConflictPolicy::Ask,
                    include_hidden,
                },
            });
        }
        self.start_sftp_transfers(window, cx);
    }

    pub(super) fn retry_sftp_transfer(
        &mut self,
        id: Uuid,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.sftp.finished.iter().position(|item| {
            item.job.id == id
                && matches!(item.status, TransferStatus::Failed(_))
                && item.job.can_retry()
        }) && let Some(item) = self.sftp.finished.remove(index)
        {
            let mut job = item.job;
            job.options.conflict = ConflictPolicy::Ask;
            self.sftp.queued.push_back(job);
            self.start_sftp_transfers(window, cx);
        }
    }

    pub(in crate::app) fn focus_sftp_conflict(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_tab == MainTab::Sftp
            && self.sftp.conflict().is_some()
            && self.sftp.file_operation.is_none()
            && self.connection_ui.confirmation.is_none()
            && self.connection_ui.editor.is_none()
        {
            let current = window.focused(cx);
            if current.as_ref() != Some(&self.sftp.conflict_focus) {
                self.sftp.return_focus = current;
                window.focus(&self.sftp.conflict_focus, cx);
            }
        }
    }

    pub(super) fn resolve_sftp_conflict(
        &mut self,
        policy: Option<ConflictPolicy>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.sftp.conflict() else {
            return;
        };
        if policy == Some(ConflictPolicy::Replace) && !pending.details.can_replace {
            return;
        }
        let Some(PendingConflict { mut job, .. }) = self.sftp.conflicts.pop_front() else {
            return;
        };
        if let Some(policy) = policy {
            job.options.conflict = policy;
            self.sftp.queued.push_front(job);
        } else {
            let mut item = cancelled_transfer(job);
            item.status = TransferStatus::Skipped;
            self.sftp.finished.push_back(item);
        }
        if self.sftp.conflicts.is_empty() {
            if let Some(focus) = self.sftp.return_focus.take() {
                window.focus(&focus, cx);
            }
            self.start_sftp_transfers(window, cx);
        } else {
            self.focus_sftp_conflict(window, cx);
        }
    }

    pub(in crate::app) fn start_sftp_transfers(&mut self, window: &Window, cx: &mut Context<Self>) {
        let limit = self.config_info.state.settings.max_transfers.max(1) as usize;
        while self.sftp.conflicts.is_empty() && self.sftp.transfers.len() < limit {
            let Some(job) = self.sftp.queued.pop_front() else {
                break;
            };
            let id = job.id;
            let file = job.file.source.path.clone();
            let target = job.target.path.clone();
            let (from, to, options) = (
                job.source_remote.clone(),
                job.target_remote.clone(),
                job.options,
            );
            let progress = Arc::new(TransferProgress::default());
            let worker_progress = progress.clone();
            self.sftp.transfers.push(ActiveTransfer {
                job,
                started_at: Instant::now(),
                progress: progress.clone(),
            });
            let work = cx.background_spawn(async move {
                let from = file_endpoint(&file, from.as_deref())?;
                let to = file_endpoint(&target, to.as_deref())?;
                copy_between(from, to, options, &worker_progress)
            });

            cx.spawn(async move |this, cx| {
                let mut previous = None;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(125))
                        .await;
                    let active = this
                        .update(cx, |app, cx| {
                            if !app
                                .sftp
                                .transfers
                                .iter()
                                .any(|transfer| transfer.job.id == id)
                            {
                                return false;
                            }
                            let bytes = (progress.bytes(), progress.total_bytes());
                            if previous != Some(bytes) && app.current_tab == MainTab::Sftp {
                                cx.notify();
                            }
                            previous = Some(bytes);
                            true
                        })
                        .unwrap_or(false);
                    if !active {
                        break;
                    }
                }
            })
            .detach();

            cx.spawn_in(window, async move |this, cx| {
                let result = work.await;
                let _ = this.update_in(cx, |app, window, cx| {
                    app.finish_sftp_transfer(id, result, window, cx)
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn finish_sftp_transfer(
        &mut self,
        id: Uuid,
        result: Result<TransferReceipt, CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .sftp
            .transfers
            .iter()
            .position(|item| item.job.id == id)
        else {
            return;
        };
        let transfer = self.sftp.transfers.remove(index);
        let job = transfer.job;
        let status = match result {
            Ok(receipt) => {
                self.push_log(
                    "success",
                    crate::i18n::Message::Named("已传输", receipt.name.clone()),
                    cx,
                );
                if let Some(warning) = receipt.cleanup_warning {
                    self.push_log("warning", warning, cx);
                }
                let pane = self.sftp.pane(job.target.side);
                let expected_id = job.target_remote.as_ref().map(|remote| remote.id.as_str());
                if pane.path() == job.target.path
                    && pane.remote.as_ref().map(|remote| remote.id.as_str()) == expected_id
                {
                    self.handle_sftp_action(SftpAction::Refresh(job.target.side), window, cx);
                }
                TransferStatus::done(id, receipt.name, cx)
            }
            Err(CoreError::TransferConflict(details)) if !transfer.progress.is_cancelled() => {
                self.sftp
                    .conflicts
                    .push_back(PendingConflict { job, details });
                self.focus_sftp_conflict(window, cx);
                cx.notify();
                return;
            }
            Err(_) if transfer.progress.is_cancelled() => TransferStatus::Cancelled,
            Err(err) => {
                let reason = err.to_string();
                self.push_log("danger", job.failure_message(&reason), cx);
                TransferStatus::Failed(reason)
            }
        };
        self.sftp.finished.push_back(FinishedTransfer {
            total: transfer.progress.total_bytes().or(job.file.bytes),
            bytes: transfer.progress.bytes(),
            job,
            status,
        });
        self.start_sftp_transfers(window, cx);
    }
}
