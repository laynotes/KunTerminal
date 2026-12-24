//! Project the timeline into bounded model messages. Never truncate an original
//! answer, command or user message. Tool bodies may be shortened in storage
//! only when the user explicitly opts out of retaining them.
use std::{borrow::Cow, ops::Range};

use kun_core::ai::{ChatRequest, Message, redact};
use kun_proto::AiContextSettings;
use uuid::Uuid;

use super::super::context::{Budget, Costs, message_tokens};
use super::{ToolRunState, Turn, TurnStep};

const COMPACT_OUTPUT: usize = 180;
const COMPACT_QUESTION: usize = 512;
const COMPACT_ANSWER: usize = 600;
const COMPACT_SNIPPET: usize = 240;

fn exit_label(code: Option<i32>) -> String {
    code.map_or_else(|| "unavailable".into(), |value| value.to_string())
}

pub(super) fn clip(text: &str, limit: usize) -> String {
    const MARK: &str = "\n… [truncated] …\n";
    if text.len() <= limit || text.chars().nth(limit).is_none() {
        return text.to_owned();
    }
    let Some(space) = limit.checked_sub(MARK.chars().count()).filter(|&n| n > 2) else {
        return text.chars().take(limit).collect();
    };
    let head = space * 2 / 3;
    let tail = space - head;
    let start = text.char_indices().nth(head).unwrap().0;
    let end = text.char_indices().rev().nth(tail - 1).unwrap().0;
    format!("{}{MARK}{}", &text[..start], &text[end..])
}

// Use one range for sending, estimating, and manual compaction. Retrying an
// earlier turn excludes all later messages. A draft has no active turn yet.
struct Window {
    prior: Range<usize>,
    active: Option<usize>,
}

impl Window {
    fn new(turns: &[Turn], id: Option<Uuid>, budget: Budget) -> Self {
        let active = id.and_then(|id| turns.iter().position(|turn| turn.id == id));
        let end = active.unwrap_or(turns.len());
        Self {
            prior: end.saturating_sub(budget.history_turns)..end,
            active,
        }
    }

    fn can_compact(&self, turns: &[Turn]) -> bool {
        turns[self.prior.clone()]
            .iter()
            .any(|turn| can_compact(turn, false))
            || self
                .active
                .is_some_and(|index| can_compact(&turns[index], true))
    }

    fn apply(&self, turns: &mut [Turn], stage: Stage, preserve: bool) -> usize {
        if stage == Stage::Original {
            return 0;
        }
        let mut freed = turns[self.prior.clone()]
            .iter_mut()
            .map(|turn| compact(turn, preserve, false))
            .sum::<usize>();
        if stage == Stage::All
            && let Some(index) = self.active
        {
            freed += compact(&mut turns[index], preserve, true);
        }
        freed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Original,
    Prior,
    All,
}

// Rendering the indicator must not run the redaction regexes against megabytes
// of logs every frame. Only the Send projection can leave this module for an API.
#[derive(Clone, Copy)]
enum Projection {
    Estimate,
    Send,
}

impl Projection {
    fn clean(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::Estimate => Cow::Borrowed(text),
            Self::Send => Cow::Owned(redact(text)),
        }
    }

    fn prior_summary(self, turn: &Turn, budget: Budget, compact: bool) -> Option<String> {
        let limit = (budget.tool_chars / 16).clamp(400, if compact { 420 } else { 6_000 });
        let mut lines = Vec::new();
        let mut used = 0;
        let mut add = |header: String, body: &str, compacted: bool| {
            let cap = if compacted { 96 } else { (limit / 3).max(180) };
            let snippet = clip(&self.clean(body), cap);
            let line = format!("{header} {snippet}");
            let available = limit.saturating_sub(used);
            lines.push(clip(&line, available));
            used += line.chars().count() + 1;
            used + 60 < limit && lines.len() < 10
        };
        for step in turn.steps.iter().rev() {
            if let TurnStep::Tool(run) = step
                && run.state != ToolRunState::Running
            {
                let command = clip(&self.clean(&run.command_or_target), 100);
                if !add(
                    format!(
                        "- [{:?}] {command} (exit={})",
                        run.state,
                        exit_label(run.exit_code)
                    ),
                    &run.output,
                    run.compacted || compact && run.output.chars().nth(COMPACT_OUTPUT).is_some(),
                ) {
                    break;
                }
            }
        }
        if let Some(plan) = &turn.inline_plan {
            for step in plan.steps.iter().rev() {
                if let Some(result) = &step.result
                    && !add(
                        format!("- {}", clip(&self.clean(&step.proposal.command), 100)),
                        result,
                        compact,
                    )
                {
                    break;
                }
            }
        }
        lines.reverse();
        (!lines.is_empty()).then(|| format!("Prior turn tool summary:\n{}", lines.join("\n")))
    }

    fn user(self, turn: &Turn, active: bool, compact: bool) -> Message {
        let mut content = self.clean(&turn.model_prompt()).into_owned();
        if compact {
            content = clip(&content, COMPACT_QUESTION);
        }
        if !active {
            for file in turn.files() {
                content.push_str(&format!("\nCloud IDE: {}", self.clean(&file.chip_label())));
            }
        }
        if let Some(snippet) = &turn.attached_snippet {
            let snippet = self.clean(snippet);
            let snippet = if compact {
                clip(&snippet, COMPACT_SNIPPET)
            } else {
                snippet.into_owned()
            };
            content.push_str(&format!("\n\n```\n{snippet}\n```"));
        }
        Message {
            role: "user".into(),
            content,
            native_call: None,
        }
    }

    fn observations(
        self,
        active: &Turn,
        budget: Budget,
        compact: bool,
        preserve: bool,
        messages: &mut Vec<Message>,
    ) {
        // Work backwards so a large early log cannot hide the newest result.
        let start = messages.len();
        let mut recent = 0;
        let mut remaining = budget.tool_chars;
        for step in active.steps.iter().rev() {
            if remaining < 100 {
                break;
            }
            let message = match step {
                TurnStep::Thought { text } if text.trim().is_empty() => continue,
                TurnStep::Thought { text } => Message {
                    role: "assistant".into(),
                    content: clip(
                        &self.clean(text),
                        remaining.min(if recent <= 2 { 600 } else { 100 }),
                    ),
                    native_call: None,
                },
                TurnStep::Tool(run) => {
                    if run.state == ToolRunState::Running {
                        continue;
                    }
                    recent += 1;
                    let cap = if recent <= 2 {
                        (budget.tool_chars / 6).clamp(400, 48_000)
                    } else if recent <= 10 {
                        (budget.tool_chars / 36).clamp(200, 4_000)
                    } else {
                        220
                    };
                    let command = clip(&self.clean(&run.command_or_target), 512.min(remaining / 3));
                    let header = format!(
                        "Tool `{}` ({command}) [state={:?}, exit_code={}, switched_user={:?}]:\n",
                        run.tool_name,
                        run.state,
                        exit_label(run.exit_code),
                        run.switched_user,
                    );
                    let space = remaining.saturating_sub(header.chars().count());
                    if space < 32 && recent > 1 {
                        break;
                    }
                    let body = self.clean(&run.output);
                    let space = cap.min(space);
                    let output = if run.compacted || compact {
                        // Don't refill the freed space with older observations
                        // that weren't present before compaction.
                        if run.compacted || preserve {
                            let original = body.chars().take(space).count();
                            remaining -= original.saturating_sub(COMPACT_OUTPUT);
                        }
                        clip(&body, COMPACT_OUTPUT.min(space))
                    } else {
                        clip(&body, space)
                    };
                    Message {
                        role: "tool".into(),
                        native_call: run.native_call.clone(),
                        content: clip(&format!("{header}{output}"), remaining),
                    }
                }
            };
            remaining -= message.content.chars().count();
            messages.push(message);
        }
        messages[start..].reverse();
    }

    fn history(
        self,
        turns: &[Turn],
        window: &Window,
        budget: Budget,
        stage: Stage,
        preserve: bool,
    ) -> Vec<Message> {
        let mut messages = Vec::new();
        for turn in &turns[window.prior.clone()] {
            let compact = turn.compacted || stage != Stage::Original && can_compact(turn, false);
            messages.push(self.user(turn, false, compact));
            if let Some(content) = self.prior_summary(turn, budget, compact) {
                messages.push(Message {
                    role: "tool".into(),
                    content,
                    native_call: None,
                });
            }
            if let Some(answer) = &turn.final_answer
                && !answer.trim().is_empty()
            {
                messages.push(Message {
                    role: "assistant".into(),
                    content: clip(
                        &self.clean(answer),
                        if compact { COMPACT_ANSWER } else { 2_000 },
                    ),
                    native_call: None,
                });
            }
        }
        if let Some(index) = window.active {
            messages.push(self.user(&turns[index], true, false));
            self.observations(
                &turns[index],
                budget,
                stage == Stage::All,
                preserve,
                &mut messages,
            );
        }
        messages
    }
}

fn can_compact(turn: &Turn, active: bool) -> bool {
    turn.steps.iter().any(|step| {
        matches!(step, TurnStep::Tool(run)
            if !run.compacted && run.state != ToolRunState::Running
                && run.output.chars().nth(COMPACT_OUTPUT).is_some())
    }) || (!active
        && !turn.compacted
        && (turn.model_prompt().chars().nth(COMPACT_QUESTION).is_some()
            || turn
                .final_answer
                .as_deref()
                .is_some_and(|t| t.chars().nth(COMPACT_ANSWER).is_some())
            || turn
                .attached_snippet
                .as_deref()
                .is_some_and(|t| t.chars().nth(COMPACT_SNIPPET).is_some())
            || turn.inline_plan.as_ref().is_some_and(|plan| {
                !plan.pending()
                    && plan.steps.iter().any(|s| {
                        s.result
                            .as_deref()
                            .is_some_and(|t| t.chars().nth(COMPACT_OUTPUT).is_some())
                    })
            })))
}

fn compact(turn: &mut Turn, preserve_outputs: bool, active: bool) -> usize {
    if !can_compact(turn, active) {
        return 0;
    }
    let mut freed = 0;
    let mut shorten = |body: &mut String| {
        freed += body.chars().count().saturating_sub(COMPACT_OUTPUT);
        if !preserve_outputs {
            *body = clip(&redact(body), COMPACT_OUTPUT);
        }
    };
    for step in &mut turn.steps {
        if let TurnStep::Tool(run) = step
            && !run.compacted
            && run.state != ToolRunState::Running
            && run.output.chars().nth(COMPACT_OUTPUT).is_some()
        {
            shorten(&mut run.output);
            run.compacted = true;
        }
    }
    if !active && !turn.compacted {
        if let Some(plan) = &mut turn.inline_plan
            && !plan.pending()
        {
            for step in &mut plan.steps {
                if let Some(result) = &mut step.result {
                    shorten(result);
                }
            }
        }
        let saved = |text: &str, cap| text.chars().count().saturating_sub(cap);
        freed += saved(&turn.model_prompt(), COMPACT_QUESTION)
            + saved(
                turn.final_answer.as_deref().unwrap_or_default(),
                COMPACT_ANSWER,
            )
            + saved(
                turn.attached_snippet.as_deref().unwrap_or_default(),
                COMPACT_SNIPPET,
            );
        turn.compacted = true;
    }
    freed
}

pub fn compact_turns_outputs(
    turns: &mut [Turn],
    active: Option<Uuid>,
    budget: Budget,
    preserve_outputs: bool,
) -> usize {
    Window::new(turns, active, budget).apply(turns, Stage::All, preserve_outputs)
}

/// Remove complete older turns first, then the oldest exchanges within the
/// active turn. A native call and its observation are always a single Message.
fn trim_oldest(history: &mut Vec<Message>, total: u64, threshold: u64, has_active: bool) {
    // A draft's prompt is already counted in the base cost. All history
    // entries are then from prior turns and may be dropped as complete groups.
    let active = if has_active {
        history
            .iter()
            .rposition(|m| m.role == "user")
            .unwrap_or(history.len())
    } else {
        history.len()
    };
    let mut tokens = total;
    let mut start = 0;
    while tokens > threshold && start < active {
        tokens = tokens.saturating_sub(message_tokens(&history[start]));
        start += 1;
        if tokens <= threshold {
            while start < active && history[start].role != "user" {
                start += 1;
            }
        }
    }
    if tokens > threshold && active < history.len() {
        let latest = history
            .iter()
            .rposition(|m| m.role == "tool")
            .unwrap_or(active);
        let mut first = active + 1;
        while tokens > threshold && first < latest {
            tokens = tokens.saturating_sub(message_tokens(&history[first]));
            first += 1;
        }
        history.drain(active + 1..first);
    }
    history.drain(..start);
}

// Preview each stage on borrowed turns. Only the request builder commits
// compaction to the timeline. Rendering the ring never clones or mutates it.
fn projected_history(
    turns: &[Turn],
    window: &Window,
    budget: Budget,
    settings: &AiContextSettings,
    base: Costs,
    request: Option<&ChatRequest>,
) -> (Vec<Message>, Stage) {
    let projection = if request.is_some() {
        Projection::Send
    } else {
        Projection::Estimate
    };
    let project =
        |stage| projection.history(turns, window, budget, stage, settings.preserve_outputs);
    let mut stage = Stage::Original;
    let mut messages = project(stage);
    // The request sends this prompt separately. Keep the active user boundary
    // until trimming is complete, without counting its tokens twice.
    let duplicate = request.zip(window.active).is_some_and(|(request, index)| {
        !request.prompt.trim().is_empty()
            && request.prompt.trim() == turns[index].model_prompt().trim()
            && messages.last().is_some_and(|m| m.role == "user")
            && turns[index]
                .attached_snippet
                .as_deref()
                .is_none_or(|s| request.context.contains(&redact(s)))
    });
    if settings.auto_compact {
        let total = |messages: &[Message]| {
            base.with_history(&messages[..messages.len() - usize::from(duplicate)])
                .total()
        };
        let threshold = budget.threshold(settings);
        let mut used = total(&messages);
        if used >= threshold {
            if turns[window.prior.clone()]
                .iter()
                .any(|t| can_compact(t, false))
            {
                stage = Stage::Prior;
                messages = project(stage);
                used = total(&messages);
            }
            if used >= threshold && window.active.is_some_and(|i| can_compact(&turns[i], true)) {
                stage = Stage::All;
                messages = project(stage);
                used = total(&messages);
            }
            trim_oldest(&mut messages, used, threshold, window.active.is_some());
        }
    }
    if duplicate {
        messages.pop();
    }
    (messages, stage)
}

pub fn estimate_history(
    turns: &[Turn],
    active: Option<Uuid>,
    budget: Budget,
    settings: &AiContextSettings,
    base: Costs,
) -> (Costs, bool) {
    let window = Window::new(turns, active, budget);
    let (messages, _) = projected_history(turns, &window, budget, settings, base, None);
    (base.with_history(&messages), window.can_compact(turns))
}

pub fn build_llm_history(
    turns: &mut [Turn],
    active_turn_id: Uuid,
    settings: &AiContextSettings,
    model_name: &str,
    request: &ChatRequest,
) -> Vec<Message> {
    let budget = Budget::new(model_name, settings);
    let window = Window::new(turns, Some(active_turn_id), budget);
    let (messages, stage) = projected_history(
        turns,
        &window,
        budget,
        settings,
        Costs::for_request(request),
        Some(request),
    );
    window.apply(turns, stage, settings.preserve_outputs);
    messages
}
