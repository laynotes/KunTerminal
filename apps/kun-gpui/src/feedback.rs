//! The timeout belongs to the displayed result. Replacing or dismissing it
//! drops the GPUI task, even when the next result has exactly the same text.
use std::{ops::Deref, time::Duration};

use gpui_kit::{Context, Task};

pub(crate) const FEEDBACK_DURATION: Duration = Duration::from_secs(5);

pub(crate) struct Timed<T> {
    value: T,
    _timeout: Task<()>,
}

impl<T> Timed<T> {
    pub(crate) fn new<V: 'static>(
        value: T,
        cx: &mut Context<V>,
        dismiss: impl FnOnce(&mut V) + 'static,
    ) -> Self {
        Self::with_duration(value, FEEDBACK_DURATION, cx, dismiss)
    }

    pub(crate) fn with_duration<V: 'static>(
        value: T,
        duration: Duration,
        cx: &mut Context<V>,
        dismiss: impl FnOnce(&mut V) + 'static,
    ) -> Self {
        let timer = cx.background_executor().timer(duration);
        let timeout = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                dismiss(view);
                cx.notify();
            });
        });
        Self {
            value,
            _timeout: timeout,
        }
    }
}

impl<T> Deref for Timed<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

/// Keep input validation visible until it is corrected. An operation result
/// in the same field, such as a failed save, expires independently.
pub(crate) enum FormError {
    Validation(String),
    Operation(Timed<String>),
}

impl Deref for FormError {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Validation(message) => message,
            Self::Operation(message) => message,
        }
    }
}
