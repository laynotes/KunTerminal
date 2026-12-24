//! The in-memory conversation and in-flight execution remain bound to a
//! window and scope. Only inert transcripts cross a restart.
mod record;
mod search;
#[cfg(test)]
mod tests;
mod view;
mod worker;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext, Context, Entity, Window,
    component::input::{InputEvent, InputState},
};
use kun_core::ai::{ChatSummary, redact};
use uuid::Uuid;

use self::record::Transcript;
use self::worker::{Event, Job, Reply, Request, Worker};
use super::{AiPanel, SubDrawer, Turn, ai_error};
use crate::{app::ai_settings::context_settings, i18n::tr, persistence::DesktopRuntime};

// Pane ids can change on restart. Local panes share the machine's history
// while retaining distinct in-memory drafts, execution targets and approvals.
fn storage_scope(scope: &str) -> &str {
    if scope.starts_with("pane:") {
        "local"
    } else {
        scope
    }
}

#[derive(Default)]
struct Scope {
    current: Option<ChatSummary>,
    saved: Vec<ChatSummary>,
    generation: u64,
    loading: bool,
    last_stream: Option<Instant>,
}

impl Scope {
    fn next_timestamp(&self) -> i64 {
        let now = jiff::Timestamp::now().as_millisecond();
        self.saved
            .iter()
            .chain(self.current.iter())
            .map(|item| item.updated_ms.saturating_add(1))
            .max()
            .unwrap_or(now)
            .max(now)
    }

    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = false;
    }
}

pub(super) struct History {
    worker: Option<Worker>,
    scopes: HashMap<String, Scope>,
    pub(super) limit: usize,
    auto_save: bool,
    search: Entity<InputState>,
    matches: search::Matches,
    name: Entity<InputState>,
    renaming: Option<Uuid>,
    deleting: Option<Uuid>,
}

fn excerpt(text: &str, limit: usize) -> String {
    // Redact before clipping: a clipped value could lose its field name.
    redact(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn summary(turns: &[Turn], current: Option<&ChatSummary>) -> ChatSummary {
    let first = turns.first();
    let last = turns.last();
    ChatSummary {
        id: current.map_or_else(Uuid::new_v4, |c| c.id),
        title: current
            .map(|c| c.title.clone())
            .or_else(|| first.map(|t| excerpt(&t.user_prompt, 52)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr("历史对话").into()),
        preview: last
            .map(|t| excerpt(t.final_answer.as_deref().unwrap_or(&t.user_prompt), 140))
            .unwrap_or_default(),
        updated_ms: jiff::Timestamp::now().as_millisecond(),
    }
}

impl History {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AiPanel>) -> Self {
        let settings = context_settings(cx);
        let search = cx.new(|cx| InputState::new(window, cx));
        crate::i18n::placeholder(&search, "搜索标题或对话内容", window, cx);
        let name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |panel, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                panel.search_chats(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&name, |panel, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                panel.rename_chat(cx);
            }
        })
        .detach();
        let worker = cx
            .try_global::<DesktopRuntime>()
            .map(|runtime| runtime.config.clone())
            .and_then(|store| {
                let Ok((worker, rx)) = Worker::for_panel(store) else {
                    cx.defer_in(window, |panel, _, cx| {
                        panel.copilot.error = Some(ai_error(
                            tr("无法启动历史会话服务，本次对话暂时只在窗口内保留。"),
                            cx,
                        ));
                        cx.notify();
                    });
                    return None;
                };
                cx.spawn_in(window, async move |this, cx| {
                    while let Ok(reply) = rx.recv().await {
                        if this
                            .update_in(cx, |panel, window, cx| {
                                panel.history_reply(reply, window, cx)
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                Some(worker)
            });
        cx.on_release(|panel, cx| panel.flush_chats(cx)).detach();
        cx.on_app_quit(|panel, cx| {
            panel.flush_chats(cx);
            std::future::ready(())
        })
        .detach();
        Self {
            worker,
            scopes: HashMap::new(),
            limit: settings.history_limit,
            auto_save: settings.auto_save,
            search,
            matches: Default::default(),
            name,
            renaming: None,
            deleting: None,
        }
    }

    fn send(&self, scope: &str, action: Job) {
        if let Some(worker) = &self.worker {
            worker.send(Request {
                scope: scope.to_owned(),
                generation: self.scopes.get(scope).map_or(0, |s| s.generation),
                action,
            });
        }
    }

    fn list(&mut self, scope: &str, restore: bool) {
        let state = self.scopes.entry(scope.to_owned()).or_default();
        state.changed();
        state.loading = self.worker.is_some();
        self.send(
            scope,
            Job::List {
                restore,
                limit: self.limit,
            },
        );
    }

    pub(super) fn mount(&mut self, scope: &str, window: &mut Window, cx: &mut Context<AiPanel>) {
        self.renaming = None;
        self.deleting = None;
        self.matches = Default::default();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if !self.scopes.contains_key(scope) {
            let sibling = self
                .scopes
                .keys()
                .any(|s| storage_scope(s) == storage_scope(scope));
            self.list(scope, !sibling && context_settings(cx).restore_last);
        }
    }

    pub(super) fn archive(&mut self, scope: &str, turns: &[Turn]) -> ChatSummary {
        let state = self.scopes.entry(scope.to_owned()).or_default();
        state.changed();
        state.current.take().unwrap_or_else(|| summary(turns, None))
    }

    pub(super) fn activate(&mut self, scope: &str, item: ChatSummary) {
        let state = self.scopes.entry(scope.to_owned()).or_default();
        state.changed();
        state.current = Some(item);
    }
}

impl AiPanel {
    pub(super) fn history_preferences_changed(&mut self, cx: &mut Context<Self>) {
        let settings = context_settings(cx);
        let history = &mut self.copilot.history;
        let enabled = !history.auto_save && settings.auto_save;
        history.auto_save = settings.auto_save;
        if settings.history_limit != history.limit {
            history.limit = settings.history_limit;
            let scopes: Vec<_> = history.scopes.keys().cloned().collect();
            for scope in scopes {
                if let Some(list) = self.copilot.archives.get_mut(&scope) {
                    list.truncate(
                        history
                            .limit
                            .saturating_sub(usize::from(history.scopes[&scope].current.is_some())),
                    );
                }
                history.list(&scope, false);
            }
        }
        if enabled {
            self.checkpoint_chat(&self.copilot.active_scope.clone(), cx);
        }
    }

    fn flush_chats(&mut self, cx: &App) {
        if self.copilot.history.worker.is_none() {
            return;
        }
        // Completed turns already have queued writes. Only a live stream may
        // have changed since its last throttled checkpoint.
        for scope in self.copilot.executions.keys().cloned().collect::<Vec<_>>() {
            self.checkpoint_chat(&scope, cx);
        }
        self.copilot.history.worker.take();
    }

    pub(super) fn checkpoint_stream(&mut self, scope: &str, cx: &App) {
        let Some(state) = self.copilot.history.scopes.get_mut(scope) else {
            return;
        };
        if state
            .last_stream
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            state.last_stream = Some(Instant::now());
            self.checkpoint_chat(scope, cx);
        }
    }

    pub(super) fn checkpoint_chat(&mut self, scope: &str, _cx: &App) {
        let state = &mut self.copilot;
        let turns = if scope == state.active_scope {
            &state.turns
        } else if let Some(saved) = state.saved_scopes.get(scope) {
            &saved.turns
        } else {
            return;
        };
        if turns.is_empty() || scope.is_empty() {
            return;
        }
        let history = &mut state.history;
        let data = history.scopes.entry(scope.to_owned()).or_default();
        data.changed();
        let mut item = summary(turns, data.current.as_ref());
        let previous = data
            .saved
            .iter()
            .find(|s| s.id == item.id)
            .map(|s| s.updated_ms);
        // New chats and renames in the same millisecond still sort in the
        // order the user saw, including when the retention count is one.
        item.updated_ms = data.next_timestamp();
        data.current = Some(item.clone());
        if let Some(list) = state.archives.get_mut(scope) {
            list.truncate(history.limit.saturating_sub(1));
        }
        if history.auto_save && history.worker.is_some() {
            data.saved.retain(|s| s.id != item.id);
            data.saved.insert(0, item.clone());
            data.saved.truncate(history.limit);
            // Evict ordinary transcripts from RAM once there is a disk copy.
            // Retain queued drafts, pending plans and rollback receipts for
            // their original window only, subject to the user's retention cap.
            if let Some(chats) = state.archives.get_mut(scope) {
                let mut recent = 0;
                chats.retain(|chat| {
                    recent += 1;
                    recent <= 20
                        || !chat.outbox.is_empty()
                        || !data.saved.iter().any(|item| item.id == chat.id)
                        || chat.turns.iter().any(|turn| {
                            !turn.rollbacks.is_empty()
                                || turn.inline_plan.as_ref().is_some_and(|plan| plan.pending())
                        })
                });
            }
            history.send(
                scope,
                Job::Save(item, Transcript::capture(turns), history.limit, previous),
            );
        }
    }

    // Completion of an already committed remote write can arrive after the
    // user cancelled the turn and even after they started a different chat.
    pub(super) fn checkpoint_late_write(&mut self, scope: &str, turn_id: Uuid, cx: &App) {
        if self.find_turn_mut(scope, turn_id).is_some() {
            self.checkpoint_chat(scope, cx);
            return;
        }
        let history = &mut self.copilot.history;
        if !history.auto_save || history.worker.is_none() {
            return;
        }
        let Some(chat) = self.copilot.archives.get(scope).and_then(|items| {
            items
                .iter()
                .find(|chat| chat.turns.iter().any(|t| t.id == turn_id))
        }) else {
            return;
        };
        let Some(data) = history.scopes.get_mut(scope) else {
            return;
        };
        let updated_ms = data.next_timestamp();
        let Some(item) = data.saved.iter_mut().find(|item| item.id == chat.id) else {
            return;
        };
        let previous = item.updated_ms;
        item.updated_ms = updated_ms;
        let item = item.clone();
        data.changed();
        history.send(
            scope,
            Job::Save(
                item,
                Transcript::capture(&chat.turns),
                history.limit,
                Some(previous),
            ),
        );
    }

    fn history_reply(&mut self, reply: Reply, window: &mut Window, cx: &mut Context<Self>) {
        let Reply {
            scope,
            generation,
            result,
            mutation,
        } = reply;
        let busy = self.queue_busy();
        let state = &mut self.copilot;
        let Some(data) = state.history.scopes.get_mut(&scope) else {
            return;
        };
        let event = match result {
            Ok(event) => event,
            Err(err) => {
                if generation == data.generation {
                    data.loading = false;
                }
                if let Some(id) = mutation {
                    if let Some(cached) = state.archives.get_mut(&scope) {
                        cached.retain(|chat| chat.id != id);
                    }
                    // Keep unsaved text in this window. Subsequent edits fork a
                    // separate conversation instead of overwriting another writer.
                    if let Some(current) = data.current.as_mut().filter(|c| c.id == id) {
                        current.id = Uuid::new_v4();
                    }
                    data.saved.retain(|item| item.id != id);
                    state.history.list(&scope, false);
                }
                state.error = Some(ai_error(crate::i18n::error(&err), cx));
                cx.notify();
                return;
            }
        };
        if generation != data.generation {
            return;
        }
        data.loading = false;
        cx.notify();
        match event {
            Event::Index(items, latest) => {
                // Never pair a changed disk version with a stale cached body.
                let stale = |id| {
                    data.saved
                        .iter()
                        .find(|item| item.id == id)
                        .is_some_and(|old| {
                            !items
                                .iter()
                                .any(|item| item.id == id && item.updated_ms == old.updated_ms)
                        })
                };
                if let Some(cached) = state.archives.get_mut(&scope) {
                    cached.retain(|chat| !stale(chat.id));
                }
                if let Some(current) = &mut data.current
                    && stale(current.id)
                {
                    current.id = Uuid::new_v4();
                }
                data.saved = items;
                if let Some((summary, chat)) = latest
                    && data.current.is_none()
                    && !state.executions.contains_key(&scope)
                    && context_settings(cx).restore_last
                {
                    let turns = if scope == state.active_scope {
                        &mut state.turns
                    } else if let Some(saved) = state.saved_scopes.get_mut(&scope) {
                        &mut saved.turns
                    } else {
                        return;
                    };
                    if turns.is_empty() {
                        data.saved.retain(|c| c.id != summary.id);
                        data.saved.insert(0, summary.clone());
                        data.current = Some(summary);
                        *turns = chat.restore();
                        if state.active_scope == scope {
                            state.scroll.handle.scroll_to_bottom();
                        }
                    }
                }
            }
            Event::Open(summary, chat) => {
                if scope != state.active_scope
                    || busy
                    || state.sub_drawer != Some(SubDrawer::History)
                {
                    return;
                }
                data.saved.retain(|c| c.id != summary.id);
                data.saved.insert(0, summary.clone());
                self.archive_active_chat();
                self.copilot.turns = chat.restore();
                self.copilot.history.activate(&scope, summary);
                self.after_chat_restore(window, cx);
                self.checkpoint_chat(&scope, cx);
            }
            Event::Saved => {}
        }
        if scope == self.copilot.active_scope && self.copilot.sub_drawer == Some(SubDrawer::History)
        {
            self.search_chats(cx);
        }
    }

    pub(super) fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.copilot;
        let history = &mut state.history;
        history.renaming = None;
        history.deleting = None;
        history.matches = Default::default();
        history
            .search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if !history
            .scopes
            .get(&state.active_scope)
            .is_some_and(|s| s.loading)
        {
            history.list(&state.active_scope, false);
        }
    }

    fn open_chat(&mut self, item: ChatSummary, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.copilot.active_scope.clone();
        if self.queue_busy() {
            self.copilot.error = Some(ai_error(tr("请先结束当前任务，再切换会话。"), cx));
            cx.notify();
            return;
        }
        let state = self
            .copilot
            .history
            .scopes
            .entry(scope.clone())
            .or_default();
        if state.current.as_ref().is_some_and(|c| c.id == item.id) {
            self.copilot.sub_drawer = None;
        } else if self
            .copilot
            .archives
            .get(&scope)
            .is_some_and(|items| items.iter().any(|c| c.id == item.id))
        {
            self.restore_archived_chat(item.id, window, cx);
            self.checkpoint_chat(&scope, cx);
        } else {
            state.changed();
            state.loading = true;
            self.copilot.history.send(&scope, Job::Open(item));
        }
        cx.notify();
    }

    fn rename_chat(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.copilot;
        let history = &mut state.history;
        let Some(id) = history.renaming else { return };
        let title = excerpt(history.name.read(cx).value().as_ref(), 80);
        if title.is_empty() {
            return;
        }
        history.renaming = None;
        let scope = &state.active_scope;
        let data = history.scopes.entry(scope.clone()).or_default();
        data.changed();
        if let Some(item) = state
            .archives
            .get_mut(scope)
            .and_then(|list| list.iter_mut().find(|c| c.id == id))
        {
            item.title = title.clone();
        }
        if let Some(item) = data.current.as_mut().filter(|c| c.id == id) {
            item.title = title.clone();
        }
        let updated_ms = data.next_timestamp();
        if let Some(index) = data.saved.iter().position(|c| c.id == id) {
            let mut changed = data.saved.remove(index);
            let previous = changed.updated_ms;
            changed.title = title;
            changed.updated_ms = updated_ms;
            data.saved.insert(0, changed.clone());
            if data.current.as_ref().is_some_and(|c| c.id == id) {
                data.current = Some(changed.clone());
            }
            history.send(scope, Job::Rename(changed, previous));
        }
        cx.notify();
    }

    fn delete_chat(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let state = &mut self.copilot;
        if state.history.deleting != Some(id) {
            return;
        }
        let busy = state.is_active_turn_running()
            || state.pending_action.is_some()
            || state.has_pending_plan();
        let scope = &state.active_scope;
        let data = state.history.scopes.entry(scope.clone()).or_default();
        if data.current.as_ref().is_some_and(|c| c.id == id) {
            if busy || !state.outbox.is_empty() {
                state.error = Some(ai_error(tr("请先结束当前任务并清空待发消息。"), cx));
                cx.notify();
                return;
            }
            data.current = None;
            state.turns.clear();
        }
        data.changed();
        state.history.deleting = None;
        if let Some(items) = state.archives.get_mut(scope) {
            items.retain(|c| c.id != id);
        }
        if let Some(i) = data.saved.iter().position(|c| c.id == id) {
            let previous = data.saved.remove(i).updated_ms;
            state.history.send(scope, Job::Delete(id, previous));
        }
        cx.notify();
    }
}
