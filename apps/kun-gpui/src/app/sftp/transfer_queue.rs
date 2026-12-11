use std::time::Duration;

use kun_core::sftp::TransferReceipt;

use super::*;

impl KunTerminalApp {
    pub(super) fn enqueue_sftp_files(
        &mut self,
        files: impl IntoIterator<Item = TransferFile>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(connection), Some(local), Some(remote)) = (
            &self.sftp.connection,
            &self.sftp.local.directory,
            &self.sftp.remote.directory,
        ) else {
            return;
        };
        let endpoint = connection.identity.clone();
        let local_path = local.path.clone();
        let remote_path = remote.path.clone();
        for file in files {
            let (target, include_hidden) = match &file.source {
                TransferSource::Local(path) => {
                    self.sftp.local.select(path.clone(), false);
                    (
                        TransferTarget::Remote(remote_path.clone()),
                        self.sftp.show_hidden,
                    )
                }
                TransferSource::Remote(path) => {
                    self.sftp.remote.select(path.clone(), false);
                    (TransferTarget::Local(local_path.clone()), true)
                }
            };
            self.sftp.queued.push_back(TransferJob {
                file,
                target,
                endpoint: endpoint.clone(),
                options: TransferOptions {
                    conflict: ConflictPolicy::Ask,
                    include_hidden,
                },
            });
        }
        self.start_next_sftp_transfer(window, cx);
    }

    pub(super) fn retry_sftp_transfer(
        &mut self,
        index: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sftp.finished.get(index).is_some_and(|item| {
            matches!(item.status, TransferStatus::Failed(_)) && self.sftp.can_retry(item)
        }) {
            return;
        }
        if let Some(item) = self.sftp.finished.remove(index) {
            let mut job = item.job;
            job.options.conflict = ConflictPolicy::Ask;
            self.sftp.queued.push_back(job);
            self.start_next_sftp_transfer(window, cx);
        }
    }

    pub(in crate::app) fn focus_sftp_conflict(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_tab == MainTab::Sftp
            && self.sftp.conflict.is_some()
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
        let Some(pending) = self.sftp.conflict.as_ref() else {
            return;
        };
        if policy == Some(ConflictPolicy::Replace) && !pending.details.can_replace {
            return;
        }
        let Some(PendingConflict { mut job, .. }) = self.sftp.conflict.take() else {
            return;
        };
        if let Some(focus) = self.sftp.return_focus.take() {
            window.focus(&focus, cx);
        } else {
            window.blur(cx);
        }

        match policy {
            Some(policy) => {
                job.options.conflict = policy;
                self.sftp.queued.push_front(job);
            }
            None => {
                self.push_log("info", &format!("已跳过「{}」", job.file.name), cx);
                self.sftp.finished.push_back(FinishedTransfer {
                    total: job.file.bytes,
                    job,
                    bytes: 0,
                    status: TransferStatus::Skipped,
                });
            }
        }
        self.start_next_sftp_transfer(window, cx);
    }

    fn start_next_sftp_transfer(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sftp.transfer.is_some() || self.sftp.conflict.is_some() {
            return;
        }
        let Some(connection) = &self.sftp.connection else {
            return;
        };
        let Some(job) = self.sftp.queued.pop_front() else {
            return;
        };
        let client = connection.client.clone();
        let worker = client.clone();
        let (source, target, options) = (job.file.source.clone(), job.target.clone(), job.options);
        let progress = Arc::new(TransferProgress::default());
        let worker_progress = progress.clone();
        self.sftp.transfer = Some(ActiveTransfer {
            job,
            started_at: Instant::now(),
            progress: progress.clone(),
        });
        cx.notify();

        let work = cx.background_spawn(async move {
            match (source, target) {
                (TransferSource::Local(source), TransferTarget::Remote(target)) => {
                    worker.upload_with_options(&source, &target, options, &worker_progress)
                }
                (TransferSource::Remote(source), TransferTarget::Local(target)) => {
                    worker.download_with_options(&source, &target, options, &worker_progress)
                }
                _ => Err(CoreError::Internal("SFTP 传输的端点不匹配".into())),
            }
        });

        cx.spawn(async move |this, cx| {
            let mut previous_bytes = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let active = this
                    .update(cx, |this, cx| {
                        if !this
                            .sftp
                            .transfer
                            .as_ref()
                            .is_some_and(|transfer| Arc::ptr_eq(&transfer.progress, &progress))
                        {
                            return false;
                        }
                        let bytes = progress.bytes();
                        if bytes != previous_bytes && this.current_tab == MainTab::Sftp {
                            cx.notify();
                        }
                        previous_bytes = bytes;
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
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_sftp_transfer(result, client, window, cx);
            });
        })
        .detach();
    }

    fn finish_sftp_transfer(
        &mut self,
        result: Result<TransferReceipt, CoreError>,
        client: Arc<SftpConnection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(transfer) = self.sftp.transfer.take() else {
            return;
        };
        let connected = self.has_sftp_client(&client);
        if connected && client.is_closed() {
            self.close_sftp(cx);
        }

        let successful = result.is_ok();
        let job = transfer.job;
        let verb = job.file.source.verb();
        let name = &job.file.name;
        let status = match result {
            Ok(receipt) => {
                self.push_log("success", &format!("已{verb}「{}」", receipt.name), cx);
                if let Some(warning) = receipt.cleanup_warning {
                    self.push_log("warning", &warning, cx);
                }
                TransferStatus::Done { name: receipt.name }
            }
            Err(CoreError::TransferConflict(details))
                if self.has_sftp_client(&client) && !transfer.progress.is_cancelled() =>
            {
                self.sftp.conflict = Some(PendingConflict { job, details });
                self.focus_sftp_conflict(window, cx);
                cx.notify();
                return;
            }
            Err(CoreError::TransferCancelled | CoreError::TransferConflict(_)) => {
                self.push_log("info", &format!("已取消{verb}「{name}」"), cx);
                TransferStatus::Cancelled
            }
            Err(err) => {
                let message = format!("{verb}「{name}」失败。{err}");
                self.push_log("danger", &message, cx);
                TransferStatus::Failed(message)
            }
        };

        if successful {
            match &job.target {
                TransferTarget::Local(path) if self.sftp.local_path() == *path => {
                    self.handle_sftp_action(SftpAction::Refresh(Side::Local), window, cx);
                }
                TransferTarget::Remote(path)
                    if self.has_sftp_client(&client) && self.sftp.remote_path() == *path =>
                {
                    self.handle_sftp_action(SftpAction::Refresh(Side::Remote), window, cx);
                }
                _ => {}
            }
        }

        self.sftp.finished.push_back(FinishedTransfer {
            total: transfer.progress.total_bytes().or(job.file.bytes),
            bytes: transfer.progress.bytes(),
            job,
            status,
        });
        self.start_next_sftp_transfer(window, cx);
        cx.notify();
    }
}
