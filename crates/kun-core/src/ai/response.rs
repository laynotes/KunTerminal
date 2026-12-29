//! Decode OpenAI-compatible chat responses. Keep separate limits for decoded
//! content and wire traffic: many providers repeat a JSON envelope per token.
use std::collections::BTreeMap;

use async_channel::Sender;
use http_body_util::{BodyExt, Limited};
use hyper::{
    Response,
    body::{Body, Bytes},
};
use kun_proto::AiApiProvider;
use serde_json::Value;

use super::{
    RESPONSE_LIMIT, Reply, StreamEvent, TokenUsage, ai_error, parse_token_usage,
    provider_error_detail, redact,
};
use crate::CoreError;

const STREAM_LIMIT: usize = 32 * 1024 * 1024;
// Room for escaped JSON and metadata in a non-streaming response or an SSE line.
const JSON_LIMIT: usize = 8 * 1024 * 1024;
const CONTENT_TOO_LARGE: &str = "AI 回复正文和工具参数合计超过 1 MiB，请缩小问题范围或分段提问。";
const STREAM_TOO_LARGE: &str = "AI 流式传输超过 32 MiB，请分段提问。";
const JSON_TOO_LARGE: &str = "AI 响应数据超过 8 MiB，请分段提问。";
const INTERRUPTED: &str = "读取 AI 回复时连接中断，请检查网络后重试。";
const INCOMPLETE: &str = "AI 回复不完整，请重试。";
const INVALID: &str = "AI 服务返回了无效的回复格式。";
const LENGTH: &str = "AI 服务已达到输出上限，请分段提问。";
const PROVIDER_ERROR: &str = "AI 服务在生成回复时返回错误，请稍后重试。";
const FILTERED: &str = "AI 服务已过滤本次回复，请调整提问内容。";

#[cfg(test)]
pub(super) async fn read<B: Body<Data = Bytes> + Unpin>(
    response: Response<B>,
    api: &AiApiProvider,
    sink: Option<&Sender<StreamEvent>>,
    enable_tools: bool,
) -> Result<Reply, CoreError>
where
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    read_outcome(response, api, sink, enable_tools)
        .await
        .map(|(reply, _)| reply)
}

pub(super) async fn read_outcome<B: Body<Data = Bytes> + Unpin>(
    response: Response<B>,
    api: &AiApiProvider,
    sink: Option<&Sender<StreamEvent>>,
    enable_tools: bool,
) -> Result<(Reply, bool), CoreError>
where
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let status = response.status();
    let mut body = response.into_body();
    if !status.is_success() {
        // Even an unreadable, oversized or non-JSON error page has an HTTP status.
        let detail = Limited::new(body, RESPONSE_LIMIT)
            .collect()
            .await
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw.to_bytes()).ok())
            .map(|value| provider_error_detail(api, &value))
            .unwrap_or_default();
        return Err(ai_error(format!("AI 请求失败（HTTP {status}）。{detail}")));
    }

    // Some gateways ignore stream=true or send a misleading Content-Type.
    // Decide from the first non-whitespace byte and buffer bytes, not lossy
    // strings: an HTTP frame boundary can split a multibyte character.
    let mut json = None;
    let mut buf = Vec::new();
    let mut received = 0usize;
    let mut reply = Accumulator {
        enable_tools,
        ..Default::default()
    };
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| ai_error(INTERRUPTED))?;
        let Ok(chunk) = frame.into_data() else {
            continue;
        };
        received = received.saturating_add(chunk.len());
        if json.is_none() {
            json = chunk
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .map(|b| matches!(b, b'{' | b'['));
        }
        if json == Some(true) {
            if received > JSON_LIMIT {
                return Err(ai_error(JSON_TOO_LARGE));
            }
            buf.extend_from_slice(&chunk);
            continue;
        }
        if received > STREAM_LIMIT {
            return Err(ai_error(STREAM_TOO_LARGE));
        }
        if json.is_none() {
            continue;
        }
        for part in chunk.split_inclusive(|&b| b == b'\n') {
            if buf.len() + part.len() > JSON_LIMIT {
                return Err(ai_error(JSON_TOO_LARGE));
            }
            buf.extend_from_slice(part);
            if buf.ends_with(b"\n") {
                if reply.event(&buf, sink)? {
                    return reply.finish();
                }
                buf.clear();
            }
        }
    }
    if json == Some(true) {
        let message: Value = serde_json::from_slice(&buf).map_err(json_error)?;
        reply.consume(&message, false, sink)?;
    } else {
        let done = !buf.is_empty() && reply.event(&buf, sink)?;
        let usage_closed =
            reply.trailing_usage && reply.tools.is_empty() && !reply.text.trim().is_empty();
        if !done && !reply.finished && !usage_closed {
            return Err(ai_error(INCOMPLETE));
        }
    }
    reply.finish()
}

fn json_error(error: serde_json::Error) -> CoreError {
    ai_error(if error.is_eof() { INCOMPLETE } else { INVALID })
}

#[derive(Default)]
struct CallParts {
    id: Option<String>,
    name: String,
    args: String,
}

#[derive(Default)]
struct Accumulator {
    text: String,
    flushed_len: usize,
    tools: BTreeMap<u64, CallParts>,
    legacy: bool,
    usage: Option<TokenUsage>,
    trailing_usage: bool,
    payload_bytes: usize,
    finished: bool,
    tool_finished: bool,
    enable_tools: bool,
}

impl Accumulator {
    fn charge(&mut self, bytes: usize) -> Result<(), CoreError> {
        self.payload_bytes = self.payload_bytes.saturating_add(bytes);
        if self.payload_bytes > RESPONSE_LIMIT {
            return Err(ai_error(CONTENT_TOO_LARGE));
        }
        Ok(())
    }

    fn event(
        &mut self,
        line: &[u8],
        sink: Option<&Sender<StreamEvent>>,
    ) -> Result<bool, CoreError> {
        let line = line.trim_ascii();
        if let Some(ev) = line.strip_prefix(b"event:").map(<[u8]>::trim_ascii) {
            if ev.eq_ignore_ascii_case(b"done") || ev.eq_ignore_ascii_case(b"message_stop") {
                self.finished = true;
            }
            return Ok(false);
        }
        let Some(data) = line.strip_prefix(b"data:").map(<[u8]>::trim_ascii) else {
            return Ok(false); // Heartbeats and blank separators.
        };
        if data.eq_ignore_ascii_case(b"[DONE]") {
            return Ok(true);
        }
        if !data.is_empty() {
            // Never skip malformed deltas. A dropped argument fragment could
            // otherwise produce a different but syntactically valid tool call.
            let event = serde_json::from_slice(data).map_err(json_error)?;
            self.consume(&event, true, sink)?;
        }
        Ok(false)
    }

    fn consume(
        &mut self,
        data: &Value,
        stream: bool,
        sink: Option<&Sender<StreamEvent>>,
    ) -> Result<(), CoreError> {
        if data.get("error").is_some_and(|v| !v.is_null()) {
            // An SSE service can send an error after committing HTTP 200.
            // Never include the raw event, which may echo the request.
            return Err(ai_error(PROVIDER_ERROR));
        }
        let usage = parse_token_usage(data);
        if let Some(usage) = usage {
            self.usage = Some(usage);
        }
        if matches!(
            data.get("type").and_then(Value::as_str),
            Some("message_stop" | "response.completed")
        ) {
            self.finished = true;
        }
        let Some(choice) = data.pointer("/choices/0") else {
            // Standalone usage-only summary chunk after the last choice.
            if usage.is_some_and(|u| u.completion_tokens > 0 || u.total_tokens > 0)
                && !self.text.trim().is_empty()
            {
                self.trailing_usage = true;
            }
            return Ok(());
        };
        self.trailing_usage = false;
        let reason = choice["finish_reason"]
            .as_str()
            .map(|r| r.trim().to_ascii_lowercase());
        let is_length = matches!(
            reason.as_deref(),
            Some("length" | "max_tokens" | "model_length")
        );
        let message = if stream {
            &choice["delta"]
        } else {
            &choice["message"]
        };
        let start = self.text.len();
        match &message["content"] {
            Value::String(text) => {
                self.charge(text.len())?;
                self.text.push_str(text);
            }
            Value::Array(parts) => {
                for part in parts.iter().filter_map(|p| p["text"].as_str()) {
                    if self.text.len() > start {
                        self.charge(1)?;
                        self.text.push('\n');
                    }
                    self.charge(part.len())?;
                    self.text.push_str(part);
                }
            }
            Value::Null => {}
            _ => return Err(ai_error(INVALID)),
        }
        // Preserve a length-limited final JSON reply for display only, and hold
        // back tool-like prefixes so raw JSON/special tokens never flash in chat.
        if (is_length || (stream && !should_hold_tool_stream(self.enable_tools, &self.text)))
            && self.text.len() > self.flushed_len
            && let Some(sink) = sink
        {
            let _ = sink.try_send(StreamEvent::Delta(redact(&self.text[self.flushed_len..])));
            self.flushed_len = self.text.len();
        }
        let already_tool_finished = self.tool_finished;
        match reason.as_deref() {
            Some("length" | "max_tokens" | "model_length") => return Err(ai_error(LENGTH)),
            Some("content_filter" | "safety" | "recitation" | "blocklist" | "prohibited_content") => {
                return Err(ai_error(FILTERED));
            }
            Some("error") => return Err(ai_error(PROVIDER_ERROR)),
            Some("tool_calls" | "tool_use" | "function_call") => {
                self.finished = true;
                self.tool_finished = true;
            }
            Some("stop" | "end_turn" | "stop_sequence" | "eos" | "normal" | "completed" | "finished") => {
                self.finished = true;
            }
            Some("" | "null" | "none") | None => {}
            Some(_) => return Err(ai_error(INCOMPLETE)),
        }

        // The legacy function_call and the current tool_calls fields are
        // alternate protocols. Mixing them can submit the same command twice.
        // Some gateways emit a zero-value {"name":"","arguments":""} placeholder
        // on the final summary chunk; ignore that empty stub.
        if !message["function_call"].is_null() && !is_empty_function_call(&message["function_call"])
        {
            if already_tool_finished || (!self.tools.is_empty() && !self.legacy) {
                return Err(ai_error(INVALID));
            }
            self.legacy = true;
            self.append_call(0, None, &message["function_call"])?;
        }
        if !message["tool_calls"].is_null() {
            let calls = message["tool_calls"]
                .as_array()
                .ok_or_else(|| ai_error(INVALID))?;
            for (position, tool) in calls.iter().enumerate() {
                let valid_type = match &tool["type"] {
                    Value::Null => true,
                    Value::String(t) => t.is_empty() || t == "function",
                    _ => false,
                };
                if already_tool_finished || self.legacy || !valid_type {
                    return Err(ai_error(INVALID));
                }
                let index = match tool.get("index") {
                    None | Some(Value::Null) => position as u64,
                    Some(value) => value.as_u64().ok_or_else(|| ai_error(INVALID))?,
                };
                if !stream && self.tools.contains_key(&index) {
                    return Err(ai_error(INVALID));
                }
                let id = string_fragment(&tool["id"])?;
                self.append_call(index, (!id.is_empty()).then_some(id), &tool["function"])?;
            }
        }
        if let Some(norm) = reason.as_deref()
            && matches!(norm, "function_call" | "tool_calls" | "tool_use")
            && (self.tools.is_empty() || self.legacy != (norm == "function_call"))
        {
            return Err(ai_error(INCOMPLETE));
        }
        Ok(())
    }

    fn append_call(
        &mut self,
        index: u64,
        id: Option<&str>,
        function: &Value,
    ) -> Result<(), CoreError> {
        if index >= 128 || !function.is_object() {
            return Err(ai_error(INVALID));
        }
        let name = string_fragment(&function["name"])?;
        let args = string_fragment(&function["arguments"])?;
        self.charge(name.len() + args.len())?;
        if let Some(id) = id {
            // One ID cannot name two calls, and one index cannot switch
            // identities midway through an argument.
            if self
                .tools
                .iter()
                .any(|(&i, call)| i != index && call.id.as_deref() == Some(id))
            {
                return Err(ai_error(INVALID));
            }
            let slot = &mut self.tools.entry(index).or_default().id;
            match slot {
                Some(previous) if previous.as_str() != id => return Err(ai_error(INVALID)),
                None => *slot = Some(id.to_owned()),
                _ => {}
            }
        }
        let call = self.tools.entry(index).or_default();
        call.name.push_str(name);
        call.args.push_str(args);
        Ok(())
    }

    fn finish(self) -> Result<(Reply, bool), CoreError> {
        if self.text.trim().is_empty() && self.tools.is_empty() {
            return Err(ai_error("AI 服务未返回消息。"));
        }
        // Native protocol tool_calls always take precedence. When a turn offered
        // desktop tools but returned none, some gateways/models serialize their
        // tool envelope into content (with leaked special tokens); recover only a
        // whole-message envelope, never an example embedded in prose.
        let allow_text_tools = self.enable_tools && self.tools.is_empty();
        let mut reply = Reply {
            text: redact(&self.text),
            usage: self.usage,
            ..Default::default()
        };
        for parts in self.tools.into_values() {
            if !parts.args.trim_start().starts_with('{') {
                return Err(ai_error(INCOMPLETE));
            }
            let args = serde_json::from_str(&parts.args).map_err(|_| ai_error(INCOMPLETE))?;
            let request = super::ToolRequest::from_arguments(parts.name.trim(), &args, parts.id)
                .ok_or_else(|| ai_error(INCOMPLETE))?;
            reply.tool_calls.push(request);
        }
        let mut needs_retry = false;
        if allow_text_tools {
            if let Some(recovered) = super::text_tools::recover_text_tools(&self.text) {
                reply.text = redact(&recovered.text);
                reply.tool_calls = recovered.tool_calls;
            } else {
                // Evaluate retry detection on raw unredacted text so redaction of
                // trailing `api_key=...` never breaks JSON parsing.
                needs_retry = super::text_tools::needs_api_format_retry(&self.text);
            }
        }
        Ok((reply, needs_retry))
    }
}

fn should_hold_tool_stream(enable_tools: bool, text: &str) -> bool {
    if !enable_tools {
        return false;
    }
    let trimmed = text.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('{') {
        return true;
    }
    let lower: String = trimmed
        .chars()
        .take(12)
        .flat_map(char::to_lowercase)
        .collect();
    if "<tool_call".starts_with(&lower) || lower.starts_with("<tool_call") {
        return true;
    }
    if "```json".starts_with(&lower) || lower.starts_with("```json") {
        return true;
    }
    matches!(trimmed, "```" | "```\r" | "```\n" | "```\r\n")
        || trimmed.starts_with("```\n{")
        || trimmed.starts_with("```\r\n{")
}

fn is_empty_function_call(value: &Value) -> bool {
    value.as_object().is_some_and(|obj| {
        let name_empty = match obj.get("name") {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            _ => false,
        };
        let args_empty = match obj.get("arguments") {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            _ => false,
        };
        name_empty && args_empty
    })
}

fn string_fragment(value: &Value) -> Result<&str, CoreError> {
    match value {
        Value::Null => Ok(""),
        Value::String(fragment) => Ok(fragment),
        _ => Err(ai_error(INVALID)),
    }
}

#[cfg(test)]
mod tests;
