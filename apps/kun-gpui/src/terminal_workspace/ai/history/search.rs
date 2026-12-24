//! Search encrypted bodies off the UI thread. Never write a plaintext index.
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::super::model::TurnStep;
use super::*;

#[derive(Default)]
pub(super) struct Matches {
    query: String,
    hits: HashSet<Uuid>,
    cancelled: Arc<AtomicBool>,
    pending: bool,
}

impl Drop for Matches {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Matches {
    pub(super) fn contains(&self, query: &str, id: Uuid) -> bool {
        self.query == query && self.hits.contains(&id)
    }

    pub(super) fn pending(&self) -> bool {
        self.pending
    }
}

fn contains(turns: &[Turn], query: &str) -> bool {
    let found = |text: &str| text.to_lowercase().contains(query);
    turns.iter().any(|t| {
        found(&t.model_prompt())
            || t.final_answer.as_deref().is_some_and(found)
            || found(&t.streaming_text)
            || t.attached_snippet.as_deref().is_some_and(found)
            || t.steps.iter().any(|step| match step {
                TurnStep::Thought { text } => found(text),
                TurnStep::Tool(run) => found(&run.command_or_target) || found(&run.output),
            })
            || t.inline_plan.as_ref().is_some_and(|plan| {
                plan.steps
                    .iter()
                    .any(|s| found(&s.proposal.command) || s.result.as_deref().is_some_and(found))
            })
    })
}

impl AiPanel {
    pub(super) fn search_chats(&mut self, cx: &mut Context<Self>) {
        let history = &mut self.copilot.history;
        let query = history.search.read(cx).value().trim().to_lowercase();
        history.matches = Matches::default();
        if query.is_empty() || self.copilot.sub_drawer != Some(SubDrawer::History) {
            return;
        }
        let scope = self.copilot.active_scope.clone();
        history.matches.query = query.clone();
        history.matches.pending = true;
        let cancelled = history.matches.cancelled.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(220));
        cx.spawn(async move |this, cx| {
            timer.await;
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let Ok(Some(task)) = this.update(cx, |panel, cx| {
                let state = &panel.copilot;
                let data = state.history.scopes.get(&scope)?;
                let mut hits = HashSet::new();
                let mut cached = HashSet::new();
                let mut scan = |id, turns: &[Turn]| {
                    cached.insert(id);
                    if contains(turns, &query) {
                        hits.insert(id);
                    }
                };
                if let Some(current) = &data.current {
                    scan(current.id, &state.turns);
                }
                if let Some(items) = state.archives.get(&scope) {
                    for item in items {
                        scan(item.id, &item.turns);
                    }
                }
                let ids: Vec<_> = data
                    .saved
                    .iter()
                    .filter(|s| !cached.contains(&s.id))
                    .map(|s| s.id)
                    .collect();
                let store = cx.try_global::<DesktopRuntime>().map(|r| r.config.clone());
                let key = storage_scope(&scope).to_owned();
                let stop = cancelled.clone();
                Some(cx.background_executor().spawn(async move {
                    if let Some(store) = store {
                        for id in ids {
                            if stop.load(Ordering::Acquire) {
                                break;
                            }
                            if let Ok(Some(body)) = store.load_ai_chat(&key, id)
                                && let Some(chat) = Transcript::decode(body)
                                && contains(&chat.restore(), &query)
                            {
                                hits.insert(id);
                            }
                        }
                    }
                    hits
                }))
            }) else {
                return;
            };
            let hits = task.await;
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |panel, cx| {
                panel.copilot.history.matches.hits = hits;
                panel.copilot.history.matches.pending = false;
                cx.notify();
            });
        })
        .detach();
    }
}
