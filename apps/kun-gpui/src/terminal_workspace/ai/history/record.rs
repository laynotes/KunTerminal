//! Stable, inert transcript. Never serialize an execution, a rollback receipt,
//! pending requests, the editor's file identity or the provider's raw arguments.
use kun_core::ai::{AiExecutionChannel, TokenUsage, redact};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::super::model::{
    InlinePlan, KnowledgeRef, PlanPhase, PlanStep, ToolRunState, Turn, TurnStatus, TurnStep,
};

#[derive(Serialize, Deserialize)]
pub(super) struct Transcript {
    version: u8,
    turns: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    id: Uuid,
    prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    quotes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    supplements: Vec<super::super::quote::Supplement>,
    sent_at: String,
    answer: Option<String>,
    partial: String,
    error: Option<String>,
    status: TurnStatus,
    channel: AiExecutionChannel,
    steps: Vec<TurnStep>,
    plan: Option<RecordedPlan>,
    usage: Option<TokenUsage>,
    compacted: bool,
    snippet: Option<String>,
    image_names: Vec<String>,
    #[serde(default)]
    needs_reattachment: bool,
    chips: Vec<String>,
    skill: Option<String>,
    refs: Vec<KnowledgeRef>,
    login: String,
}

#[derive(Serialize, Deserialize)]
struct RecordedPlan {
    title: String,
    steps: Vec<PlanStep>,
    complete: bool,
    summarized: bool,
}

impl Transcript {
    pub(super) fn capture(turns: &[Turn]) -> Self {
        let turns = turns
            .iter()
            .map(|t| Record {
                id: t.id,
                prompt: t.user_prompt.clone(),
                quotes: t.quotes.clone(),
                supplements: t.supplements.clone(),
                sent_at: t.sent_at.clone(),
                answer: t.final_answer.clone(),
                partial: t.streaming_text.clone(),
                error: t.error.clone(),
                status: t.status,
                channel: t.channel,
                steps: t
                    .steps
                    .iter()
                    .cloned()
                    .map(|mut step| {
                        if let TurnStep::Tool(run) = &mut step {
                            run.native_call = None;
                            run.info.live.clear();
                        }
                        step
                    })
                    .collect(),
                plan: t.inline_plan.as_ref().map(|plan| RecordedPlan {
                    title: plan.title.clone(),
                    steps: plan.steps.clone(),
                    complete: plan.phase == PlanPhase::Completed,
                    summarized: plan.ai_summarized,
                }),
                usage: t.last_usage,
                compacted: t.compacted,
                snippet: t.attached_snippet.clone(),
                image_names: t.attached_images.clone(),
                needs_reattachment: t.needs_reattachment
                    || !t.images.is_empty()
                    || t.files().next().is_some(),
                chips: t.context_chips.clone(),
                skill: t.skill_badge.clone(),
                refs: t.knowledge_refs.clone(),
                login: t.workflow.login.clone(),
            })
            .collect();
        Self { version: 1, turns }
    }

    // Called by the writer, not on the GPUI thread. Redact values separately
    // so replacements cannot break JSON escaping or change field names.
    pub(super) fn encode(self) -> Result<Value, serde_json::Error> {
        fn scrub(value: &mut Value) {
            match value {
                Value::String(text) => *text = redact(text),
                Value::Object(obj) => obj.values_mut().for_each(scrub),
                Value::Array(array) => array.iter_mut().for_each(scrub),
                _ => {}
            }
        }
        let mut value = serde_json::to_value(self)?;
        scrub(&mut value);
        Ok(value)
    }

    pub(super) fn decode(value: Value) -> Option<Self> {
        let chat: Self = serde_json::from_value(value).ok()?;
        (chat.version == 1 && !chat.turns.is_empty()).then_some(chat)
    }

    pub(super) fn restore(self) -> Vec<Turn> {
        self.turns.into_iter().map(Record::restore).collect()
    }
}

impl Record {
    fn restore(self) -> Turn {
        let mut turn = Turn::new_user_turn(
            self.prompt,
            self.snippet,
            self.image_names,
            None,
            self.skill,
            self.chips,
            self.channel,
        );
        turn.id = self.id;
        turn.quotes = self.quotes;
        turn.supplements = self.supplements;
        turn.needs_reattachment = self.needs_reattachment;
        turn.sent_at = self.sent_at;
        turn.final_answer = self.answer;
        turn.streaming_text = self.partial;
        turn.error = self.error;
        turn.workflow.login = self.login;
        turn.knowledge_refs = self.refs;
        turn.compacted = self.compacted;
        turn.last_usage = self.usage;
        turn.process_expanded = false;
        turn.status = match self.status {
            TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Cancelled => self.status,
            _ => TurnStatus::Interrupted,
        };
        turn.steps = self.steps;
        for step in &mut turn.steps {
            if let TurnStep::Tool(run) = step {
                if run.state == ToolRunState::Running {
                    run.state = ToolRunState::Cancelled;
                }
                run.expanded = false;
            }
        }
        turn.react_steps = turn.tool_count();
        turn.inline_plan = self.plan.map(|record| {
            let mut plan = InlinePlan::new(record.title.clone(), None, None, Vec::new());
            plan.title = record.title;
            plan.steps = record.steps;
            plan.index = plan
                .steps
                .iter()
                .take_while(|step| step.result.is_some())
                .count();
            plan.phase = if record.complete {
                PlanPhase::Completed
            } else {
                PlanPhase::Cancelled
            };
            plan.ai_summarized = record.summarized;
            plan
        });
        turn
    }
}
