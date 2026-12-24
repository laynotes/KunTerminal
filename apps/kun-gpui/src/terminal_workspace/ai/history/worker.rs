//! Serialize disk operations for a panel. An older streaming checkpoint must
//! never overwrite a completed answer, a rename or a deletion.
use super::record::Transcript;
use kun_core::{ConfigStore, CoreError, ai::ChatSummary};
use std::{collections::HashSet, sync::mpsc, thread};
use uuid::Uuid;

pub(super) enum Job {
    Save(ChatSummary, Transcript, usize, Option<i64>),
    List { restore: bool, limit: usize },
    Open(ChatSummary),
    Delete(Uuid, i64),
    Rename(ChatSummary, i64),
}

pub(super) enum Event {
    Index(Vec<ChatSummary>, Option<(ChatSummary, Transcript)>),
    Open(ChatSummary, Transcript),
    Saved,
}

pub(super) struct Request {
    pub scope: String,
    pub generation: u64,
    pub action: Job,
}

pub(super) struct Reply {
    pub scope: String,
    pub generation: u64,
    pub result: Result<Event, CoreError>,
    pub mutation: Option<Uuid>,
}

fn load(store: &ConfigStore, key: &str, id: Uuid) -> Result<(ChatSummary, Transcript), CoreError> {
    store
        .load_ai_chat_snapshot(key, id)?
        .and_then(|(item, value)| Some((item, Transcript::decode(value)?)))
        .ok_or_else(|| CoreError::File("AI 会话记录不可用".into()))
}

fn perform(store: &ConfigStore, key: &str, job: Job) -> Result<Event, CoreError> {
    match job {
        Job::Save(summary, data, limit, previous) => {
            let json = data.encode().map_err(|e| CoreError::File(e.to_string()))?;
            store.save_ai_chat(key, &summary, &json, limit, previous)?;
        }
        Job::List { restore, limit } => {
            let mut summaries = store.list_ai_chats(key)?;
            if summaries.len() > limit {
                store.trim_ai_chats(key, limit)?;
                summaries.truncate(limit);
            }
            // A damaged chat must not block recovery of the next newest one.
            let latest = if restore {
                summaries
                    .iter()
                    .find_map(|item| load(store, key, item.id).ok())
            } else {
                None
            };
            return Ok(Event::Index(summaries, latest));
        }
        Job::Open(summary) => {
            let (summary, data) = load(store, key, summary.id)?;
            return Ok(Event::Open(summary, data));
        }
        Job::Delete(id, previous) => store.delete_ai_chat(key, id, previous)?,
        Job::Rename(summary, previous) => store.rename_ai_chat(key, &summary, previous)?,
    }
    Ok(Event::Saved)
}

fn process(
    store: &ConfigStore,
    request: Request,
    tx: &async_channel::Sender<Reply>,
    conflicts: &mut HashSet<Uuid>,
) {
    let mutation = match &request.action {
        Job::Save(item, ..) | Job::Rename(item, _) => Some(item.id),
        Job::Delete(id, _) => Some(*id),
        _ => None,
    };
    // After a conflict, a queued checkpoint's expected timestamp could
    // coincide with another writer's version. Do not retry a stale chain.
    if mutation.is_some_and(|id| conflicts.contains(&id)) {
        return;
    }
    let result = perform(store, super::storage_scope(&request.scope), request.action);
    match &result {
        Err(_) => {
            if let Some(id) = mutation {
                conflicts.insert(id);
            }
        }
        Ok(Event::Open(item, _)) => {
            conflicts.remove(&item.id);
        }
        Ok(Event::Index(items, _)) => {
            // A refresh rebinds edits to the newly loaded versions.
            for item in items {
                conflicts.remove(&item.id);
            }
        }
        _ => {}
    }
    if !matches!(result, Ok(Event::Saved)) {
        let _ = tx.try_send(Reply {
            scope: request.scope,
            generation: request.generation,
            result,
            mutation,
        });
    }
}

pub(super) struct Worker {
    #[cfg(test)]
    inline: Option<(
        ConfigStore,
        async_channel::Sender<Reply>,
        std::cell::RefCell<HashSet<Uuid>>,
    )>,
    sender: Option<mpsc::Sender<Request>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(store: ConfigStore) -> std::io::Result<(Self, async_channel::Receiver<Reply>)> {
        let (sender, receiver) = mpsc::channel::<Request>();
        let (tx, rx) = async_channel::unbounded();
        let handle = thread::Builder::new()
            .name("kun-chat-history".into())
            .spawn(move || {
                let mut deferred = None;
                let mut conflicts = HashSet::new();
                while let Some(mut request) = deferred.take().or_else(|| receiver.recv().ok()) {
                    // Coalesce consecutive writes for the same chat only.
                    while let Job::Save(ref summary, _, _, previous) = request.action {
                        let Ok(mut next) = receiver.try_recv() else {
                            break;
                        };
                        if next.scope == request.scope
                            && matches!(&next.action, Job::Save(item,..) if item.id == summary.id)
                        {
                            if let Job::Save(_, _, _, expected) = &mut next.action {
                                *expected = previous;
                            }
                            request = next;
                        } else {
                            deferred = Some(next);
                            break;
                        }
                    }
                    process(&store, request, &tx, &mut conflicts);
                }
            })?;
        Ok((
            Self {
                #[cfg(test)]
                inline: None,
                sender: Some(sender),
                handle: Some(handle),
            },
            rx,
        ))
    }

    // GPUI's deterministic test scheduler cannot be woken from an OS
    // thread. Drive the same store and response handler on the test thread.
    pub fn for_panel(
        store: ConfigStore,
    ) -> std::io::Result<(Self, async_channel::Receiver<Reply>)> {
        #[cfg(test)]
        {
            let (tx, rx) = async_channel::unbounded();
            Ok((
                Self {
                    inline: Some((store, tx, Default::default())),
                    sender: None,
                    handle: None,
                },
                rx,
            ))
        }
        #[cfg(not(test))]
        Self::start(store)
    }

    pub fn send(&self, request: Request) -> bool {
        #[cfg(test)]
        if let Some((store, tx, conflicts)) = &self.inline {
            process(store, request, tx, &mut conflicts.borrow_mut());
            return true;
        }
        self.sender
            .as_ref()
            .is_some_and(|tx| tx.send(request).is_ok())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
