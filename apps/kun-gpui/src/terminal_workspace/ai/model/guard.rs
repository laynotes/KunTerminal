//! A fresh guard belongs to one execution, including a user-requested continuation.
use std::hash::{DefaultHasher, Hash, Hasher};

use kun_core::ai::AiToolCall;
use kun_proto::AiInvestigationSettings;

use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    Budget,
    Repetition,
    Failures(usize),
}

impl PauseReason {
    pub fn label(self) -> String {
        match self {
            Self::Budget => tr("已用完本轮排查步数").to_owned(),
            Self::Repetition => tr("已阻止第三次相似调用").to_owned(),
            Self::Failures(count) if crate::i18n::english() => {
                format!("Paused after {count} consecutive tool failures")
            }
            Self::Failures(count) => format!("工具连续失败 {count} 次，已暂停排查"),
        }
    }

    pub fn summary_prompt(self) -> String {
        let reason = match self {
            Self::Budget => "The step budget was exhausted.".to_owned(),
            Self::Repetition => {
                "A third consecutive similar call was blocked before execution.".to_owned()
            }
            Self::Failures(count) => format!("{count} consecutive tool calls failed."),
        };
        format!(
            "{reason} Summarize confirmed findings, open questions and a different next approach in the user's language. Use only the observations already collected. Do not call tools or assume queued actions ran."
        )
    }
}

// Never keep a second copy of a command, file payload or proposed memory in
// the guard. A match can only pause execution, never authorize an operation.
#[derive(Default)]
pub struct LoopGuard {
    recent: [Option<u64>; 2],
    failures: usize,
}

impl LoopGuard {
    pub fn check(
        &self,
        used: usize,
        settings: AiInvestigationSettings,
        next: Option<&AiToolCall>,
    ) -> Option<PauseReason> {
        if self.failures >= settings.failure_limit {
            Some(PauseReason::Failures(self.failures))
        } else if settings.max_steps.is_some_and(|limit| used >= limit) {
            Some(PauseReason::Budget)
        } else if settings.detect_repeats
            && self.recent[0].is_some()
            && self.recent[0] == self.recent[1]
            && next.is_some_and(|call| Some(fingerprint(call)) == self.recent[0])
        {
            Some(PauseReason::Repetition)
        } else {
            None
        }
    }

    pub fn remember(&mut self, call: &AiToolCall) {
        self.recent = [self.recent[1], Some(fingerprint(call))];
    }

    pub fn finish(&mut self, failed: bool) {
        self.failures = if failed {
            self.failures.saturating_add(1)
        } else {
            0
        };
    }
}

fn fingerprint(call: &AiToolCall) -> u64 {
    let mut hash = DefaultHasher::new();
    call.name().hash(&mut hash);
    call.switch_action_id().hash(&mut hash);
    match call {
        AiToolCall::ExecCommand { command, .. } => hash_command(command, &mut hash),
        AiToolCall::ListFiles { path, .. } => path.trim_end_matches('/').hash(&mut hash),
        AiToolCall::ReadFile { remote_path, .. } => remote_path.hash(&mut hash),
        AiToolCall::WriteFile {
            remote_path,
            content,
            backup,
            overwrite,
            ..
        } => {
            (remote_path, content, backup, overwrite).hash(&mut hash);
        }
        AiToolCall::CheckServer {
            services,
            mounts,
            top_processes,
            journal_unit,
            ..
        } => {
            (services, mounts, top_processes.is_some(), journal_unit).hash(&mut hash);
        }
        AiToolCall::ProposeMemory { note } => note.trim().hash(&mut hash),
    }
    hash.finish()
}

// Ignore cosmetic changes and repeated log probes that only vary the line
// count. Preserve case, paths, service names and ordinary numeric arguments.
fn hash_command(command: &str, hash: &mut DefaultHasher) {
    let mut words = command
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .peekable();
    let mut log_probe = false;
    while let Some(word) = words.next() {
        if matches!(word, "--no-pager" | "2>&1" | "2>/dev/null") {
            continue;
        }
        if log_probe {
            let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if matches!(word, "-n" | "--lines") && words.peek().is_some_and(|s| numeric(s)) {
                words.next();
                continue;
            }
            if ["-n", "--lines=", "-"]
                .iter()
                .any(|prefix| word.strip_prefix(prefix).is_some_and(numeric))
            {
                continue;
            }
        }
        if matches!(word, "|" | "&&" | "||" | ";") {
            log_probe = false;
        } else if matches!(word, "head" | "tail" | "journalctl") {
            log_probe = true;
        }
        word.hash(hash);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AiExecutionChannel, Turn, TurnStatus};
    use super::*;

    fn command(line: &str) -> AiToolCall {
        AiToolCall::ExecCommand {
            command: line.to_owned(),
            reason: String::new(),
            switch_action_id: None,
        }
    }

    #[test]
    fn stops_before_third_similar_attempt_and_preserves_distinct_targets() {
        let mut guard = LoopGuard::default();
        let first = command("journalctl -u app -n 20");
        let second = command(" journalctl   -u app --no-pager --lines=50 ");
        let third = command("journalctl -u app -n100 2>&1");
        guard.remember(&first);
        assert_eq!(guard.check(1, Default::default(), Some(&second)), None);
        guard.remember(&second);
        assert_eq!(
            guard.check(2, Default::default(), Some(&third)),
            Some(PauseReason::Repetition)
        );
        assert_eq!(
            guard.check(2, Default::default(), Some(&first)),
            Some(PauseReason::Repetition)
        );
        let other = command("journalctl -u app2 -n 20");
        assert_eq!(guard.check(2, Default::default(), Some(&other)), None);
        guard.remember(&other);
        assert_eq!(guard.check(3, Default::default(), Some(&first)), None);
    }

    #[test]
    fn ignores_reason_and_read_limits_but_distinguishes_account_and_payload() {
        let read = |limit, switch| AiToolCall::ReadFile {
            remote_path: "/etc/app.conf".into(),
            max_bytes: Some(limit),
            switch_action_id: switch,
            reason: format!("read {limit} bytes"),
        };
        let mut guard = LoopGuard::default();
        guard.remember(&read(512, None));
        guard.remember(&read(1024, None));
        assert_eq!(
            guard.check(2, Default::default(), Some(&read(2048, None))),
            Some(PauseReason::Repetition)
        );
        assert_eq!(
            guard.check(
                2,
                Default::default(),
                Some(&read(2048, Some("root".into())))
            ),
            None
        );
        let write = |content: &str| AiToolCall::WriteFile {
            remote_path: "/etc/app.conf".into(),
            content: content.into(),
            overwrite: true,
            backup: true,
            switch_action_id: None,
            reason: String::new(),
        };
        guard.remember(&write("a"));
        guard.remember(&write("a"));
        assert_eq!(guard.check(4, Default::default(), Some(&write("b"))), None);
        assert_eq!(
            guard.check(4, Default::default(), Some(&write("a"))),
            Some(PauseReason::Repetition)
        );
    }

    #[test]
    fn failed_calls_stop_even_with_a_followup_queued_and_never_cross_executions() {
        let mut guard = LoopGuard::default();
        let other = LoopGuard::default();
        let pending = command("touch /tmp/unexpected");
        for failed in [true, true, false, true, true] {
            guard.finish(failed);
            assert_eq!(guard.check(5, Default::default(), Some(&pending)), None);
        }
        guard.finish(true);
        assert_eq!(
            guard.check(6, Default::default(), Some(&pending)),
            Some(PauseReason::Failures(3))
        );
        assert_eq!(
            guard.check(6, Default::default(), None),
            Some(PauseReason::Failures(3))
        );
        assert_eq!(other.check(6, Default::default(), Some(&pending)), None);
    }

    #[test]
    fn checks_presets_and_custom_limits_before_every_queued_call() {
        let guard = LoopGuard::default();
        let pending = command("uptime");
        for limit in [10, 20, 30, 50, 37] {
            let settings = AiInvestigationSettings {
                max_steps: Some(limit),
                ..Default::default()
            };
            assert_eq!(guard.check(limit - 1, settings, Some(&pending)), None);
            assert_eq!(
                guard.check(limit, settings, Some(&pending)),
                Some(PauseReason::Budget)
            );
            assert_eq!(
                guard.check(limit, settings, None),
                Some(PauseReason::Budget)
            );
        }
    }

    #[test]
    fn unlimited_only_removes_the_step_limit_and_repetition_can_be_disabled_independently() {
        let pending = command("uptime");
        for failure_limit in [2, 3, 5] {
            let mut guard = LoopGuard::default();
            let mut settings = AiInvestigationSettings {
                max_steps: None,
                failure_limit,
                ..Default::default()
            };
            guard.remember(&pending);
            guard.remember(&pending);
            assert_eq!(
                guard.check(1_000, settings, Some(&pending)),
                Some(PauseReason::Repetition)
            );
            settings.detect_repeats = false;
            assert_eq!(guard.check(1_000, settings, Some(&pending)), None);
            for _ in 1..failure_limit {
                guard.finish(true);
                assert_eq!(guard.check(1_000, settings, Some(&pending)), None);
            }
            guard.finish(true);
            let reason = PauseReason::Failures(failure_limit);
            assert_eq!(guard.check(1_000, settings, Some(&pending)), Some(reason));
            assert!(reason.label().contains(&failure_limit.to_string()));
            assert!(reason.summary_prompt().contains(&failure_limit.to_string()));
        }
    }

    #[test]
    fn checks_budget_within_a_batch_and_resumes_for_ten_more_steps_only_once() {
        let guard = LoopGuard::default();
        let mut turn = Turn::new_user_turn(
            "inspect".to_owned(),
            None,
            vec![],
            None,
            None,
            vec![],
            AiExecutionChannel::BackgroundSsh,
        );
        assert_eq!(turn.investigation.max_steps, Some(20));
        let pending = command("uptime");
        assert_eq!(guard.check(19, turn.investigation, Some(&pending)), None);
        assert_eq!(
            guard.check(20, turn.investigation, Some(&pending)),
            Some(PauseReason::Budget)
        );
        assert_eq!(
            guard.check(20, turn.investigation, None),
            Some(PauseReason::Budget)
        );
        for (used, reason) in [(20, PauseReason::Budget), (3, PauseReason::Failures(3))] {
            turn.react_steps = used;
            turn.pause_reason = Some(reason);
            turn.status = TurnStatus::Summarizing;
            assert!(turn.resume().is_none());
            turn.fail_request("summary unavailable".to_owned());
            assert_eq!(turn.status, TurnStatus::Paused);
            assert!(turn.resume().is_some());
            assert_eq!(turn.investigation.max_steps, Some(used + 10));
            assert_eq!(turn.react_steps, used);
            assert_eq!(turn.pause_reason, None);
            assert_eq!(turn.error, None);
            assert!(turn.resume().is_none());
        }
    }
}
