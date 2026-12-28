//! Recover desktop tool proposals that a model or gateway emitted as message
//! text (for example `{"reply":...,"tool_call":...}` or `<tool_call>` blocks
//! polluted with special-token tags) when native `tool_calls` are absent.
//!
//! Recovery never executes fragments embedded in prose or examples: the whole
//! (tag-stripped) reply must be a single tool envelope. Unparseable proposals
//! can trigger one format-correction retry through native tool calling instead.
use serde_json::{Map, Value};
use std::sync::LazyLock;

use super::{ToolRequest, parse_cli_tool};

pub(crate) const KNOWN_TOOLS: &[&str] = &[
    "exec_command",
    "read_file",
    "write_file",
    "list_files",
    "check_server",
    "propose_memory",
];
const MAX_CALLS: usize = 8;
const MAX_CANDIDATE_JSON_STARTS: usize = 64;

// Model chat templates use delimiters such as <tool_call:6124c78e>, </arg_value:...>
// or <tool_call>. Some gateways leak them into content without closing the JSON.
static SPECIAL_TOKENS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)</?(?:tool_calls?|arg_(?:key|value))(?::[0-9a-f]{4,})?\s*>|(?:tool_calls?|arg_(?:key|value)):[0-9a-f]{4,}\s*>",
    )
    .expect("static special token pattern")
});

pub(crate) fn strip_special_tokens(text: &str) -> String {
    SPECIAL_TOKENS.replace_all(text, "").into_owned()
}

static TOOL_CALL_TAGS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?is)<tool_call\b[^>]*>(.*?)</tool_call\s*>")
        .expect("static tool_call tag pattern")
});

pub(crate) fn is_known_tool_object(value: &Value) -> bool {
    value
        .get("tool")
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .is_some_and(|name| KNOWN_TOOLS.contains(&name))
}

pub(crate) fn looks_like_tool_proposal(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if let Some(single) = obj.get("tool_call")
        && is_known_tool_object(single)
    {
        return true;
    }
    if let Some(Value::Array(calls)) = obj.get("tool_calls")
        && !calls.is_empty()
        && calls.len() <= MAX_CALLS
        && calls.iter().all(is_known_tool_object)
    {
        return true;
    }
    false
}

pub(crate) struct TextToolRecovery {
    pub text: String,
    pub tool_calls: Vec<ToolRequest>,
}

fn parse_cli_or_named_tool(value: &Value, envelope: &Value) -> Option<ToolRequest> {
    if value.get("tool").is_some() {
        let mut owned = value.clone();
        if let Some(obj) = owned.as_object_mut()
            && !obj.contains_key("remaining_steps")
            && let Some(steps) = envelope.get("remaining_steps")
        {
            obj.insert("remaining_steps".into(), steps.clone());
        }
        return parse_cli_tool(&owned);
    }
    let obj = value.as_object()?;
    let name = obj.get("name")?.as_str()?;
    if !KNOWN_TOOLS.contains(&name) {
        return None;
    }
    let mut args = Map::new();
    for key in ["arguments", "parameters"] {
        if let Some(extra) = obj.get(key)
            && !extra.is_null()
        {
            for (k, v) in extra.as_object()? {
                args.insert(k.clone(), v.clone());
            }
        }
    }
    for (k, v) in obj {
        if !matches!(k.as_str(), "tool" | "name" | "arguments" | "parameters") {
            args.insert(k.clone(), v.clone());
        }
    }
    if !args.contains_key("remaining_steps")
        && let Some(steps) = envelope.get("remaining_steps")
    {
        args.insert("remaining_steps".into(), steps.clone());
    }
    ToolRequest::from_arguments(name, &Value::Object(args), None)
}

fn unwrap_fence(text: &str) -> &str {
    let trimmed = text.trim();
    for prefix in ["```json", "```JSON", "```"] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && let Some(inner) = rest.strip_suffix("```")
            && !inner.trim().starts_with("```")
        {
            return inner.trim();
        }
    }
    trimmed
}

fn close_open_brackets(candidate: &str) -> Option<String> {
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in candidate.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.pop() != Some(ch) {
                    return None;
                }
            }
            _ => {}
        }
    }
    // Never synthesize characters inside an unterminated string value, and cap
    // closing depth so runaway output cannot turn into a large proposal.
    if in_string || stack.is_empty() || stack.len() > 16 {
        return None;
    }
    let mut closed = String::from(candidate);
    while let Some(end) = stack.pop() {
        closed.push(end);
    }
    Some(closed)
}

fn parse_envelope(text: &str) -> Option<Value> {
    let candidate = unwrap_fence(text);
    if let Ok(value) = serde_json::from_str::<Value>(candidate) {
        return Some(value);
    }
    // Close only containers left open when a special token swallowed trailing
    // brackets; command strings themselves are never altered or truncated.
    let closed = close_open_brackets(candidate)?;
    serde_json::from_str::<Value>(&closed).ok()
}

/// Attempt to interpret the whole reply as a tool-call envelope. Returns None
/// for plain answers, prose containing examples, or invalid tool arguments.
pub(crate) fn recover_text_tools(body: &str) -> Option<TextToolRecovery> {
    let trimmed = body.trim();
    // Qwen/Llama-style tag blocks: <tool_call>{...}</tool_call> one or more times.
    if trimmed.contains("<tool_call") {
        let mut calls = Vec::new();
        let mut bare_blocks = true;
        let mut cursor = 0usize;
        for cap in TOOL_CALL_TAGS.captures_iter(trimmed) {
            let (Some(whole), Some(inner_match)) = (cap.get(0), cap.get(1)) else {
                return None;
            };
            let Some(gap) = trimmed.get(cursor..whole.start()) else {
                return None;
            };
            if !strip_special_tokens(gap).trim().is_empty() || calls.len() >= MAX_CALLS {
                return None;
            }
            let inner = inner_match.as_str().trim();
            if let Some(value) = parse_envelope(inner) {
                if value.get("tool_call").is_some() || value.get("tool_calls").is_some() {
                    bare_blocks = false;
                    break;
                }
                if let Some(request) = parse_cli_or_named_tool(&value, &value) {
                    calls.push(request);
                    cursor = whole.end();
                    continue;
                }
            }
            bare_blocks = false;
            break;
        }
        if bare_blocks
            && !calls.is_empty()
            && strip_special_tokens(&trimmed[cursor..]).trim().is_empty()
        {
            return Some(TextToolRecovery {
                text: String::new(),
                tool_calls: calls,
            });
        }
        // Otherwise fall through to single-envelope recovery on tag-stripped text.
    }
    let stripped = strip_special_tokens(body);
    let cleaned = unwrap_fence(&stripped);
    let value = parse_envelope(cleaned)?;
    if !value.is_object() {
        return None;
    }
    let single = value.get("tool_call");
    let batch = value.get("tool_calls");
    let tool_calls = match (single, batch) {
        (Some(one), None) => vec![parse_cli_or_named_tool(one, &value)?],
        (None, Some(Value::Array(list))) if !list.is_empty() && list.len() <= MAX_CALLS => list
            .iter()
            .map(|item| parse_cli_or_named_tool(item, &value))
            .collect::<Option<Vec<_>>>()?,
        (None, None) if is_known_tool_object(&value) => {
            vec![parse_cli_or_named_tool(&value, &value)?]
        }
        _ => return None,
    };
    let text = value
        .get("reply")
        .or_else(|| value.get("summary"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    Some(TextToolRecovery { text, tool_calls })
}

/// Detect an attempted desktop tool call that `recover_text_tools` could not
/// safely execute (prose around JSON, unknown structure, unclosed string, etc.).
/// Used only to decide whether one native-tool-calling format retry is worthwhile.
pub(crate) fn needs_api_format_retry(body: &str) -> bool {
    if recover_text_tools(body).is_some() {
        return false;
    }
    let stripped = strip_special_tokens(body);
    let trimmed = unwrap_fence(&stripped);
    let Some(last_marker) = trimmed
        .rfind("\"tool_call\"")
        .max(trimmed.rfind("\"tool_calls\""))
        .or_else(|| trimmed.rfind("tool_call"))
    else {
        return false;
    };
    let mut checked = 0usize;
    for (idx, _) in trimmed[..last_marker].rmatch_indices('{') {
        if checked >= MAX_CANDIDATE_JSON_STARTS {
            break;
        }
        checked += 1;
        let mut stream = serde_json::Deserializer::from_str(&trimmed[idx..]).into_iter::<Value>();
        if let Some(Ok(val)) = stream.next()
            && (looks_like_tool_proposal(&val)
                || (is_known_tool_object(&val) && val.get("tool_call").is_none()))
        {
            return true;
        }
    }
    // A stream cut off inside a string cannot be JSON-parsed; only flag when the
    // reply itself starts as a tool envelope mentioning a known tool.
    if trimmed.starts_with('{') && last_marker < 64 {
        return KNOWN_TOOLS.iter().any(|tool| trimmed.contains(tool));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_envelope_and_special_token_pollution() {
        let command = r#"if (Test-Path 'C:\Users\layco\.claude\settings.json') { Get-Content -Raw 'C:\Users\layco\.claude\settings.json' } else { 'NO_SETTINGS_FILE' }"#;
        let raw = format!(
            r#"{{"reply":"先查看 settings.json 现状","tool_call":{{"tool":"exec_command","command":{command_json},"reason":"检查配置"}}</arg_value:6124c78e></tool_call:6124c78e>tool_calls:6124c78e>"#,
            command_json = serde_json::to_string(command).unwrap(),
        );
        let recovered = recover_text_tools(&raw).unwrap();
        assert_eq!(recovered.text, "先查看 settings.json 现状");
        assert_eq!(recovered.tool_calls.len(), 1);
        assert!(recovered.tool_calls[0].native.is_none());
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::ExecCommand { command: got, .. } if got == command)
        );

        let batch = r#"{"reply":"分两步核对","tool_calls":[{"tool":"exec_command","command":"pwd"},{"tool":"exec_command","command":"whoami"}],"remaining_steps":["核对权限"]}"#;
        let recovered = recover_text_tools(batch).unwrap();
        assert_eq!(recovered.tool_calls.len(), 2);
        assert_eq!(recovered.tool_calls[0].remaining_steps, ["核对权限"]);
    }

    #[test]
    fn recovers_named_tool_blocks_and_fenced_json() {
        let named = "<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"ss -lntp\",\"reason\":\"查端口\"}}</tool_call>";
        let recovered = recover_text_tools(named).unwrap();
        assert_eq!(recovered.tool_calls.len(), 1);

        let two = "<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"pwd\"}}</tool_call>\n<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"whoami\"}}</tool_call>";
        assert_eq!(recover_text_tools(two).unwrap().tool_calls.len(), 2);
        let with_prose = "先执行这两个：\n<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"pwd\"}}</tool_call>";
        assert!(recover_text_tools(with_prose).is_none());

        let wrapped_envelope = "<tool_call>{\"reply\":\"看端口\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"ss -lntp\"}}</tool_call>";
        let recovered = recover_text_tools(wrapped_envelope).unwrap();
        assert_eq!(recovered.text, "看端口");
        assert_eq!(recovered.tool_calls.len(), 1);
        let fenced = "```json\n{\"reply\":\"看目录\",\"tool_call\":{\"tool\":\"list_files\",\"path\":\"/tmp\"}}\n```";
        let recovered = recover_text_tools(fenced).unwrap();
        assert_eq!(recovered.text, "看目录");
    }

    #[test]
    fn never_extracts_prose_examples_or_unknown_tools() {
        for bad in [
            "示例：{\"reply\":\"x\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"pwd\"}}",
            "{\"reply\":\"说明文档\",\"tool_call\":{\"tool\":\"unknown_tool\",\"command\":\"pwd\"}}",
            "普通回答：建议运行 ls 查看。",
            "{\"tool_call\":{\"tool\":\"exec_command\",\"command\":\" \"}}",
            "{\"tool_call\":{\"tool\":\"exec_command\",\"arguments\":\"pwd\"}}",
        ] {
            assert!(recover_text_tools(bad).is_none(), "{bad}");
        }
        assert!(!needs_api_format_retry(
            "{\"reply\":\"说明文档\",\"tool_call\":{\"tool\":\"unknown_tool\",\"command\":\"pwd\"}}"
        ));
        assert!(!needs_api_format_retry(
            "日志里提到了 tool_call 字样，但没有 JSON。"
        ));
    }

    #[test]
    fn flags_malformed_proposals_for_retry() {
        let mixed = "我先读一下配置：{\"reply\":\"核对\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"cat settings.json\"}}";
        assert!(recover_text_tools(mixed).is_none());
        assert!(needs_api_format_retry(mixed));
        let truncated = "{\"reply\":\"读配置\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"Get-Content 'C:\\U";
        assert!(needs_api_format_retry(truncated));
    }
}
