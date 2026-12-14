use super::{english, error, tr};

// Feedback may remain visible across language changes. Keep the original
// values separate from the labels until the controls are drawn.
#[derive(Clone)]
pub(crate) enum Message {
    Plain(String),
    Named(&'static str, String),
    Failure(&'static str, String),
    Test(String, String),
    LoadedConfig(String, usize),
    Deleted(usize),
    TransferFailed(String, String),
    EndpointFailure {
        switching: bool,
        name: String,
        detail: String,
    },
}

impl Message {
    pub fn text(&self) -> String {
        match self {
            Self::Plain(value) => error(value),
            Self::LoadedConfig(path, count) => {
                format!("{} {path}  ·  {}: {count}", tr("已加载配置"), tr("连接数"))
            }
            Self::Deleted(1) if english() => "Deleted 1 item".into(),
            Self::Deleted(count) if english() => format!("Deleted {count} items"),
            Self::Deleted(count) => format!("已删除 {count} 项"),
            Self::TransferFailed(name, reason) if english() => {
                format!("Could not transfer “{name}”. {}", error(reason))
            }
            Self::TransferFailed(name, reason) => format!("传输「{name}」失败。{}", error(reason)),
            Self::Named(label, name) if english() => format!("{} “{name}”", tr(label)),
            Self::Named(label, name) => format!("{label}「{name}」"),
            Self::Failure(label, detail) => format!("{} {}", tr(label), error(detail)),
            Self::Test(message, latency) if latency.is_empty() => error(message),
            Self::Test(message, latency) => format!("{} · {latency}", error(message)),
            Self::EndpointFailure {
                switching,
                name,
                detail,
            } => {
                let action = if *switching { "切换到" } else { "连接到" };
                let detail = error(detail);
                if english() {
                    format!("{} “{name}” failed. {detail}", tr(action))
                } else {
                    format!("{action}「{name}」失败。{detail}")
                }
            }
        }
    }
}

impl From<String> for Message {
    fn from(value: String) -> Self {
        Self::Plain(value)
    }
}

impl From<&str> for Message {
    fn from(value: &str) -> Self {
        Self::Plain(value.to_owned())
    }
}
