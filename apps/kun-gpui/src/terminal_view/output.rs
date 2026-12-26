use std::collections::VecDeque;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gpui_kit::{Context, EventEmitter};
use kun_core::forward::{DetectedService, PortOutputDetector};
use kun_terminal::{AlacrittyEngine, PtyEvent, ReplayChunk, TerminalEngine};

use super::{TerminalSessionStatus, TerminalView};

// Match the session service's history limit when attached to an older service.
const LEGACY_HISTORY_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) struct BackgroundOutput;

impl EventEmitter<BackgroundOutput> for TerminalView {}

pub(crate) struct DetectedPortEvent {
    pub connection_id: String,
    pub service: DetectedService,
}

impl EventEmitter<DetectedPortEvent> for TerminalView {}

#[derive(Default, PartialEq, Eq)]
enum Activity {
    #[default]
    Visible,
    Background,
    Unread,
}

impl Activity {
    fn set_visible(&mut self, visible: bool) {
        if visible {
            *self = Self::Visible;
        } else if *self == Self::Visible {
            *self = Self::Background;
        }
    }
}

#[derive(Default)]
pub(super) struct TerminalOutput {
    pub(super) viewport: Option<(u16, u16)>,
    // Only needed until we receive sized history or the pane is measured.
    unmeasured: Option<VecDeque<u8>>,
    legacy_restore: Option<Instant>,
    activity: Activity,
    port_detector: PortOutputDetector,
}

impl TerminalOutput {
    fn await_history(&mut self) {
        self.legacy_restore = Some(Instant::now());
        if self.viewport.is_none() {
            self.unmeasured = Some(VecDeque::new());
        }
    }

    pub(super) fn feed_live(&mut self, engine: &mut AlacrittyEngine, bytes: &[u8]) -> bool {
        self.feed(engine, bytes);
        if bytes.is_empty() || self.activity != Activity::Background {
            return false;
        }
        // Old services send a burst of raw history without a replay boundary.
        // Only suppress that initial burst, not a hidden pane's entire lifetime.
        if self
            .legacy_restore
            .is_some_and(|start| start.elapsed() < Duration::from_millis(500))
        {
            return false;
        }
        self.activity = Activity::Unread;
        true
    }

    pub(super) fn feed(&mut self, engine: &mut AlacrittyEngine, bytes: &[u8]) {
        if let Some(pending) = &mut self.unmeasured {
            pending.extend(bytes);
            pending.drain(..pending.len().saturating_sub(LEGACY_HISTORY_LIMIT));
        } else {
            engine.feed(bytes);
        }
    }

    fn replay(&mut self, engine: &mut AlacrittyEngine, mut chunks: Vec<ReplayChunk>) {
        super::command_run::compact_replay(&mut chunks);
        super::command_capture::compact_capture_replay(&mut chunks);
        // The service sends replay before any live bytes. Historical resizes
        // only affect the emulator, never the running PTY.
        self.legacy_restore = None;
        self.unmeasured = None;
        for chunk in chunks {
            engine.resize(chunk.cols.into(), chunk.rows.into());
            engine.feed(&chunk.data);
        }
        if let Some((cols, rows)) = self.viewport {
            engine.resize(cols.into(), rows.into());
        }
    }

    pub(super) fn measure(&mut self, engine: &mut AlacrittyEngine, cols: u16, rows: u16) -> bool {
        // Ignore collapsed layout frames. The first usable measurement must
        // reach the PTY even if it happens to match the initial grid.
        if cols < 2 || rows == 0 || self.viewport == Some((cols, rows)) {
            return false;
        }
        self.viewport = Some((cols, rows));
        engine.resize(cols.into(), rows.into());
        if let Some(mut pending) = self.unmeasured.take() {
            engine.feed(pending.make_contiguous());
            // Do not answer queries from a previous attachment a second time.
            let _ = engine.take_pty_responses();
        }
        true
    }
}

impl TerminalView {
    pub(crate) fn set_tab_visible(&mut self, visible: bool) {
        self.output.activity.set_visible(visible);
    }

    pub(crate) fn has_unread_output(&self) -> bool {
        self.output.activity == Activity::Unread
    }

    pub(crate) fn start_output(
        &mut self,
        rx: Receiver<PtyEvent>,
        restored: bool,
        cx: &mut Context<Self>,
    ) {
        self.status = TerminalSessionStatus::Active;
        self.sync_cursor_blink(cx);
        if restored {
            self.output.await_history();
        }
        cx.spawn(async move |this, cx| {
            let mut next = rx.recv().await.ok();
            while let Some(event) = next.take() {
                let updated = match event {
                    PtyEvent::Replay(chunks) => this.update(cx, |view, cx| {
                        // A newly created daemon session can already have printed its
                        // first prompt before we attach. Never drive later steps or a
                        // restored session from scrollback.
                        if !restored && view.awaiting_login_prompt() {
                            for chunk in &chunks {
                                view.observe_command_output(&chunk.data, cx);
                            }
                        }
                        // Reconstruct OSC paths, never archived commands or input.
                        for chunk in &chunks {
                            view.replay_history_metadata(&chunk.data, restored);
                        }
                        view.output.replay(&mut view.engine, chunks);
                        if restored {
                            let _ = view.engine.take_pty_responses();
                        } else {
                            view.respond_to_pty();
                        }
                        if !restored {
                            view.observe_alias_output(cx);
                        }
                        cx.notify();
                    }),
                    PtyEvent::Data(mut bytes) => {
                        while bytes.len() < 64 * 1024 {
                            match rx.try_recv() {
                                Ok(PtyEvent::Data(more)) => bytes.extend(more),
                                Ok(event) => {
                                    next = Some(event);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        this.update(cx, |view, cx| {
                            let capture_display = if let Some(capture) = &mut view.capture {
                                let (done, display) = capture.feed(&bytes);
                                if done {
                                    view.capture = None;
                                }
                                display
                            } else {
                                None
                            };
                            if let Some(connection_id) = view.connection_id.clone() {
                                for service in view.output.port_detector.feed(&bytes) {
                                    cx.emit(DetectedPortEvent {
                                        connection_id: connection_id.clone(),
                                        service,
                                    });
                                }
                            }
                            let display = capture_display.as_deref().unwrap_or(&bytes);
                            let compact = view.compact_switch_echo(display);
                            let display = compact.as_deref().unwrap_or(display);
                            let hidden = view.hide_alias_echo(display);
                            let display = hidden.as_deref().unwrap_or(display);
                            if view.output.feed_live(&mut view.engine, display) {
                                cx.emit(BackgroundOutput);
                            }
                            if view.engine.take_bell() {
                                view.trigger_bell(cx);
                            }
                            view.respond_to_pty();
                            view.observe_history(&bytes, cx);
                            view.observe_command_output(&bytes, cx);
                            view.observe_alias_output(cx);
                            cx.notify();
                        })
                    }
                    PtyEvent::Exit(reason) => {
                        let _ = this.update(cx, |view, cx| view.mark_closed(&reason, cx));
                        return;
                    }
                };
                if updated.is_err() {
                    return;
                }
                if next.is_none() {
                    next = rx.recv().await.ok();
                }
            }
            let _ = this.update(cx, |view, cx| view.mark_closed("closed", cx));
        })
        .detach();
    }

    fn respond_to_pty(&mut self) {
        for response in self.engine.take_pty_responses() {
            let _ = self.transport.write(&response);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kun_terminal::TerminalPalette;

    #[test]
    fn only_the_first_unseen_live_batch_raises_the_dot() {
        let mut engine = AlacrittyEngine::new(80, 24);
        let mut output = TerminalOutput::default();
        assert!(!output.feed_live(&mut engine, b"visible"));
        output.activity.set_visible(false);
        assert!(!output.feed_live(&mut engine, b""));
        assert!(output.feed_live(&mut engine, b"first"));
        for _ in 0..100 {
            assert!(!output.feed_live(&mut engine, b"\r\nanother line"));
        }
        output.activity.set_visible(false);
        assert!(output.activity == Activity::Unread);
        output.activity.set_visible(true);
        assert!(output.activity == Activity::Visible);
        assert!(!output.feed_live(&mut engine, b"seen"));
        output.activity.set_visible(false);
        assert!(output.feed_live(&mut engine, b"new"));
    }

    #[test]
    fn replay_and_local_notices_do_not_raise_the_dot() {
        let mut engine = AlacrittyEngine::new(80, 24);
        let mut output = TerminalOutput::default();
        output.activity.set_visible(false);
        output.await_history();
        output.replay(
            &mut engine,
            vec![ReplayChunk {
                cols: 80,
                rows: 24,
                data: b"previous output".to_vec(),
            }],
        );
        output.feed(&mut engine, b"local notice");
        assert!(output.activity == Activity::Background);
        assert!(output.feed_live(&mut engine, b"live data"));
    }

    #[test]
    fn legacy_restore_does_not_silence_a_hidden_stream_forever() {
        let mut engine = AlacrittyEngine::new(80, 24);
        let mut output = TerminalOutput::default();
        output.activity.set_visible(false);
        output.await_history();
        assert!(!output.feed_live(&mut engine, b"startup burst"));
        output.legacy_restore = Some(Instant::now() - Duration::from_secs(1));
        assert!(output.feed_live(&mut engine, b"still running"));
    }

    // zsh PROMPT_SP checks whether the preceding line ended in a newline.
    fn prompt(cols: usize) -> Vec<u8> {
        let mut bytes = b"\x1b[1m\x1b[7m%\x1b[27m\x1b[1m\x1b[0m".to_vec();
        bytes.extend(std::iter::repeat_n(b' ', cols - 1));
        bytes.extend_from_slice(
            b"\r \r\r\x1b[0m\x1b[27m\x1b[24m\x1b[Juser@host ~ % \x1b[K\x1b[?2004h",
        );
        bytes
    }

    #[test]
    fn restored_hidden_tab_starts_each_prompt_at_column_zero() {
        let mut engine = AlacrittyEngine::new(100, 30);
        let mut history = prompt(134);
        for _ in 1..12 {
            history.extend_from_slice(b"\x1b[?2004l\r\r\n");
            history.extend(prompt(134));
        }
        let mut output = TerminalOutput::default();
        output.await_history();
        for chunk in history.chunks(37) {
            output.feed(&mut engine, chunk);
        }
        assert!(output.measure(&mut engine, 134, 40));
        let snap = engine.snapshot(&TerminalPalette::kun_light());
        assert_eq!(snap.cursor.col, "user@host ~ % ".len());
        for row in 0..12 {
            assert_eq!(
                engine.text_in_selection((0, row), (12, row)),
                "user@host ~ %"
            );
        }
    }

    #[test]
    fn replay_uses_original_columns_before_and_after_first_layout() {
        for measured_first in [false, true] {
            let mut engine = AlacrittyEngine::new(100, 30);
            let mut output = TerminalOutput::default();
            output.await_history();
            if measured_first {
                output.measure(&mut engine, 76, 32);
            }
            let mut first = prompt(150);
            first.extend_from_slice(b"echo 80%\r\n80%\r\n");
            output.replay(
                &mut engine,
                vec![
                    ReplayChunk {
                        cols: 150,
                        rows: 24,
                        data: first,
                    },
                    ReplayChunk {
                        cols: 110,
                        rows: 25,
                        data: prompt(110),
                    },
                ],
            );
            if !measured_first {
                assert_eq!((engine.cols(), engine.rows()), (110, 25));
                output.measure(&mut engine, 76, 32);
            }
            assert_eq!((engine.cols(), engine.rows()), (76, 32));
            assert_eq!(
                engine.text_in_selection((0, 0), (21, 0)),
                "user@host ~ % echo 80%"
            );
            assert_eq!(engine.text_in_selection((0, 1), (2, 1)), "80%");
            assert_eq!(engine.text_in_selection((0, 2), (12, 2)), "user@host ~ %");
            output.feed(&mut engine, b"live");
            assert_eq!(engine.text_in_selection((14, 2), (17, 2)), "live");
        }
    }

    #[test]
    fn first_real_measurement_syncs_even_at_default_size() {
        let mut engine = AlacrittyEngine::new(100, 30);
        let mut output = TerminalOutput::default();
        assert!(!output.measure(&mut engine, 0, 0));
        assert!(output.measure(&mut engine, 100, 30));
        assert!(!output.measure(&mut engine, 100, 30));
        assert!(output.measure(&mut engine, 50, 30));
        assert!(!output.measure(&mut engine, 1, 0));
        assert_eq!((engine.cols(), engine.rows()), (50, 30));
    }
}
