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
        r"(?i)</?(?:tool_calls?|arg_(?:key|value))(?::[0-9a-z_-]{4,})?\s*>|(?:tool_calls?|arg_(?:key|value)):[0-9a-z_-]{4,}\s*>",
    )
    .expect("static special token pattern")
});

pub(crate) fn strip_special_tokens(text: &str) -> String {
    SPECIAL_TOKENS.replace_all(text, "").into_owned()
}

struct StrippedText {
    text: String,
    had_any: bool,
    had_trailing: bool,
}

/// Remove leaked special-token delimiters only outside JSON string literals so
/// `"command"` and `"content"` values are never mutated.
fn strip_special_tokens_outside_strings(text: &str) -> StrippedText {
    let mut out = String::with_capacity(text.len());
    let mut had_any = false;
    let mut in_string = false;
    let mut escaped = false;
    let mut seg_start = 0usize;

    for (idx, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                out.push_str(&text[seg_start..=idx]);
                in_string = false;
                seg_start = idx + 1;
            }
            continue;
        }
        if ch == '"' {
            let seg = &text[seg_start..idx];
            if SPECIAL_TOKENS.is_match(seg) {
                had_any = true;
                out.push_str(&SPECIAL_TOKENS.replace_all(seg, ""));
            } else {
                out.push_str(seg);
            }
            in_string = true;
            seg_start = idx;
        }
    }

    let tail = &text[seg_start..];
    let mut had_trailing = false;
    if in_string {
        out.push_str(tail);
    } else {
        let mut last = 0usize;
        let mut last_match_end = None;
        for m in SPECIAL_TOKENS.find_iter(tail) {
            had_any = true;
            out.push_str(&tail[last..m.start()]);
            last = m.end();
            last_match_end = Some(m.end());
        }
        out.push_str(&tail[last..]);
        if let Some(end) = last_match_end {
            let after = tail[end..].trim();
            had_trailing = after.is_empty() || after == "```";
        }
    }

    StrippedText {
        text: out,
        had_any,
        had_trailing,
    }
}

static TOOL_CALL_TAGS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?is)<tool_call(?::[0-9a-z_-]{4,})?\b[^>]*>(.*?)</tool_call(?::[0-9a-z_-]{4,})?\s*>",
    )
    .expect("static tool_call tag pattern")
});

fn is_valid_function_type(value: &Value) -> bool {
    match value.get("type") {
        None | Some(Value::Null) => true,
        Some(Value::String(t)) => t.is_empty() || t == "function",
        _ => false,
    }
}

pub(crate) fn is_known_tool_object(value: &Value) -> bool {
    let name = value
        .get("tool")
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .or_else(|| {
            is_valid_function_type(value)
                .then(|| value.get("function")?.get("name")?.as_str())
                .flatten()
        });
    name.is_some_and(|name| KNOWN_TOOLS.contains(&name))
}

fn is_bare_executable_tool_object(value: &Value, from_tag_block: bool) -> bool {
    if !is_known_tool_object(value) {
        return false;
    }
    if from_tag_block || value.get("tool").is_some() || value.get("function").is_some() {
        return true;
    }
    // Outside <tool_call> tags or a tool_call/tool_calls envelope, require an
    // explicit arguments/parameters object so data like {"name":"check_server","status":"ok"}
    // is never executed as a zero-argument tool call.
    value.get("arguments").is_some_and(|v| !v.is_null())
        || value.get("parameters").is_some_and(|v| !v.is_null())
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

fn extract_args_map(raw: &Value) -> Option<Map<String, Value>> {
    match raw {
        Value::Object(map) => Some(map.clone()),
        Value::String(text) => match serde_json::from_str::<Value>(text).ok()? {
            Value::Object(map) => Some(map),
            _ => None,
        },
        _ => None,
    }
}

fn parse_cli_or_named_tool(value: &Value, envelope: &Value) -> Option<ToolRequest> {
    let obj = value.as_object()?;
    if obj.get("tool").is_none()
        && obj.get("name").is_none()
        && let Some(func) = obj.get("function")
    {
        if !is_valid_function_type(value) {
            return None;
        }
        let mut merged_env = envelope.clone();
        if let Some(steps) = obj.get("remaining_steps")
            && let Some(env_obj) = merged_env.as_object_mut()
            && !env_obj.contains_key("remaining_steps")
        {
            env_obj.insert("remaining_steps".into(), steps.clone());
        }
        return parse_cli_or_named_tool(func, &merged_env);
    }
    let has_nested_args = obj.get("arguments").is_some_and(|v| !v.is_null())
        || obj.get("parameters").is_some_and(|v| !v.is_null());
    if obj.get("tool").is_some() && !has_nested_args {
        let mut owned = value.clone();
        if let Some(owned_obj) = owned.as_object_mut()
            && !owned_obj.contains_key("remaining_steps")
            && let Some(steps) = envelope.get("remaining_steps")
        {
            owned_obj.insert("remaining_steps".into(), steps.clone());
        }
        return parse_cli_tool(&owned);
    }
    let name = obj.get("tool").or_else(|| obj.get("name"))?.as_str()?;
    if !KNOWN_TOOLS.contains(&name) {
        return None;
    }
    let mut args = Map::new();
    for key in ["arguments", "parameters"] {
        if let Some(extra) = obj.get(key)
            && !extra.is_null()
        {
            for (k, v) in extract_args_map(extra)? {
                args.insert(k, v);
            }
        }
    }
    for (k, v) in obj {
        if !matches!(
            k.as_str(),
            "tool" | "name" | "arguments" | "parameters" | "id" | "type"
        ) && !args.contains_key(k)
        {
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

fn is_json_fence_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("json") || tag.eq_ignore_ascii_case("jsonc")
}

fn unwrap_fence(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() >= 6
        && let Some(rest) = trimmed.strip_prefix("```")
        && let Some(inner_raw) = rest.strip_suffix("```")
    {
        let tag_len = inner_raw
            .bytes()
            .take_while(|b| b.is_ascii_alphabetic() || *b == b'-' || *b == b'_')
            .count();
        let (tag, after_tag) = inner_raw.split_at(tag_len);
        let valid_header = if tag.is_empty() {
            after_tag.is_empty()
                || after_tag.starts_with(char::is_whitespace)
                || after_tag.starts_with(['{', '<'])
        } else {
            is_json_fence_tag(tag) && after_tag.starts_with(char::is_whitespace)
        };
        if valid_header {
            let inner = after_tag.trim();
            if !inner.starts_with("```") {
                return inner;
            }
        }
    }
    trimmed
}

fn strip_unclosed_fence(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let tag_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphabetic() || *b == b'-' || *b == b'_')
            .count();
        let (tag, after_tag) = rest.split_at(tag_len);
        let valid_header = if tag.is_empty() {
            after_tag.starts_with(char::is_whitespace) || after_tag.starts_with(['{', '<'])
        } else {
            is_json_fence_tag(tag) && after_tag.starts_with(char::is_whitespace)
        };
        if valid_header {
            let inner = after_tag.trim();
            if !inner.starts_with("```") {
                return inner;
            }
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
            '}' | ']' if stack.pop() != Some(ch) => return None,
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

fn parse_json_maybe_closing(candidate: &str, allow_bracket_close: bool) -> Option<Value> {
    let mut cleaned = unwrap_fence(candidate);
    if allow_bracket_close && cleaned == candidate.trim() {
        cleaned = strip_unclosed_fence(cleaned);
    }
    if let Ok(value) = serde_json::from_str::<Value>(cleaned) {
        return Some(value);
    }
    // Close containers only when a leaked trailing special token swallowed
    // closing brackets; plain truncated JSON is rejected for retry instead.
    if !allow_bracket_close {
        return None;
    }
    let closed = close_open_brackets(cleaned)?;
    serde_json::from_str::<Value>(&closed).ok()
}

fn extract_envelope(value: &Value, from_tag_block: bool) -> Option<TextToolRecovery> {
    if !value.is_object() {
        return None;
    }
    let single = value.get("tool_call");
    let batch = value.get("tool_calls");
    let tool_calls = match (single, batch) {
        (Some(one), None) => vec![parse_cli_or_named_tool(one, value)?],
        (None, Some(Value::Array(list))) if !list.is_empty() && list.len() <= MAX_CALLS => list
            .iter()
            .map(|item| parse_cli_or_named_tool(item, value))
            .collect::<Option<Vec<_>>>()?,
        (None, None) if is_bare_executable_tool_object(value, from_tag_block) => {
            vec![parse_cli_or_named_tool(value, value)?]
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

/// Attempt to interpret the whole reply as a tool-call envelope. Returns None
/// for plain answers, prose containing examples, or invalid tool arguments.
pub(crate) fn recover_text_tools(body: &str) -> Option<TextToolRecovery> {
    // Stage 1: Clean standalone or fenced JSON — never strip tags or synthesize brackets.
    let unfenced = unwrap_fence(body);
    if let Ok(value) = serde_json::from_str::<Value>(unfenced) {
        return extract_envelope(&value, false);
    }

    // Stage 2: Qwen/Llama-style tag blocks: <tool_call>{...}</tool_call> one or more times.
    if unfenced
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<tool_call"))
    {
        let mut calls = Vec::new();
        let mut bare_blocks = true;
        let mut cursor = 0usize;
        for cap in TOOL_CALL_TAGS.captures_iter(unfenced) {
            let (Some(whole), Some(inner_match)) = (cap.get(0), cap.get(1)) else {
                return None;
            };
            let gap = unfenced.get(cursor..whole.start())?;
            if !strip_special_tokens(gap).trim().is_empty() || calls.len() >= MAX_CALLS {
                return None;
            }
            let inner = inner_match.as_str().trim();
            let parsed = parse_json_maybe_closing(inner, false).or_else(|| {
                let s = strip_special_tokens_outside_strings(inner);
                s.had_any
                    .then(|| parse_json_maybe_closing(&s.text, s.had_trailing))
                    .flatten()
            });
            if let Some(value) = parsed {
                if value.get("tool_call").is_some() || value.get("tool_calls").is_some() {
                    if calls.is_empty()
                        && strip_special_tokens(&unfenced[whole.end()..])
                            .trim()
                            .is_empty()
                    {
                        return extract_envelope(&value, true);
                    }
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
            && strip_special_tokens(&unfenced[cursor..]).trim().is_empty()
        {
            return Some(TextToolRecovery {
                text: String::new(),
                tool_calls: calls,
            });
        }
    }

    // Stage 3: Single JSON envelope polluted with leaked special tokens outside strings.
    let stripped = strip_special_tokens_outside_strings(body);
    if !stripped.had_any {
        return None;
    }
    let value = parse_json_maybe_closing(&stripped.text, stripped.had_trailing)?;
    extract_envelope(&value, true)
}

/// Detect an attempted desktop tool call that `recover_text_tools` could not
/// safely execute (prose around JSON, unknown structure, unclosed string, etc.).
/// Used only to decide whether one native-tool-calling format retry is worthwhile.
pub(crate) fn needs_api_format_retry(body: &str) -> bool {
    if recover_text_tools(body).is_some() {
        return false;
    }
    // Check tag presence before stripping so prose-wrapped <tool_call> blocks are caught.
    let has_tool_tag =
        body.to_ascii_lowercase().contains("<tool_call") || SPECIAL_TOKENS.is_match(body);
    if TOOL_CALL_TAGS.captures_iter(body).any(|cap| {
        cap.get(1).is_some_and(|inner| {
            let content = inner.as_str();
            content.contains('{') && KNOWN_TOOLS.iter().any(|tool| content.contains(tool))
        })
    }) {
        return true;
    }

    let stripped = strip_special_tokens(body);
    let trimmed = strip_unclosed_fence(unwrap_fence(&stripped));
    let mut last_anchor = trimmed
        .rfind("\"tool_call\"")
        .max(trimmed.rfind("\"tool_calls\""));
    for tool in KNOWN_TOOLS {
        let needle = format!("\"{tool}\"");
        if let Some(pos) = trimmed.rfind(&needle) {
            last_anchor = Some(last_anchor.map_or(pos, |cur| cur.max(pos)));
        }
    }
    let Some(last_anchor) = last_anchor else {
        return false;
    };
    for (idx, _) in trimmed[..last_anchor]
        .rmatch_indices('{')
        .take(MAX_CANDIDATE_JSON_STARTS)
    {
        let mut stream = serde_json::Deserializer::from_str(&trimmed[idx..]).into_iter::<Value>();
        if let Some(Ok(val)) = stream.next()
            && (looks_like_tool_proposal(&val)
                || (is_bare_executable_tool_object(&val, has_tool_tag)
                    && val.get("tool_call").is_none()
                    && val.get("tool_calls").is_none()))
        {
            return true;
        }
    }
    // A truncated JSON envelope (including long multibyte replies or unclosed
    // fences) cannot be parsed by serde_json; avoid flagging valid non-tool JSON.
    let mentions_known_tool = KNOWN_TOOLS
        .iter()
        .any(|tool| trimmed.contains(&format!("\"{tool}\"")));
    if mentions_known_tool {
        if has_tool_tag && trimmed.contains('{') {
            return true;
        }
        if trimmed.starts_with('{')
            && serde_json::from_str::<Value>(trimmed).is_err()
            && (trimmed.contains("\"tool_call\"")
                || trimmed.contains("\"tool_calls\"")
                || trimmed.starts_with("{\"tool\"")
                || trimmed.starts_with("{\"name\"")
                || trimmed.starts_with("{\"type\""))
        {
            return true;
        }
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

        let two_hex = "<tool_call:6124c78e>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"pwd\"}}</tool_call:6124c78e>\n<TOOL_CALL:6124c78e>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"whoami\"}}</TOOL_CALL:6124c78e>";
        assert_eq!(recover_text_tools(two_hex).unwrap().tool_calls.len(), 2);

        let with_prose = "先执行这两个：\n<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"pwd\"}}</tool_call>";
        assert!(recover_text_tools(with_prose).is_none());
        assert!(needs_api_format_retry(with_prose));

        let wrapped_envelope = "<tool_call>{\"reply\":\"看端口\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"ss -lntp\"}}</tool_call>";
        let recovered = recover_text_tools(wrapped_envelope).unwrap();
        assert_eq!(recovered.text, "看端口");
        assert_eq!(recovered.tool_calls.len(), 1);

        let fenced = "```json\n{\"reply\":\"看目录\",\"tool_call\":{\"tool\":\"list_files\",\"path\":\"/tmp\"}}\n```";
        assert_eq!(recover_text_tools(fenced).unwrap().text, "看目录");

        let fenced_mixed_case = "```Json\n{\"reply\":\"看目录\",\"tool_call\":{\"tool\":\"list_files\",\"path\":\"/tmp\"}}\n```";
        assert_eq!(
            recover_text_tools(fenced_mixed_case).unwrap().text,
            "看目录"
        );
    }

    #[test]
    fn preserves_special_tokens_inside_json_string_literals() {
        let cmd = "grep '<tool_call>foo</tool_call>' app.log # </arg_value:6124c78e>";
        let raw = serde_json::json!({
            "reply": "查日志",
            "tool_call": { "tool": "exec_command", "command": cmd }
        })
        .to_string();
        let recovered = recover_text_tools(&raw).unwrap();
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::ExecCommand { command, .. } if command == cmd)
        );

        let content = "prompt: <tool_call>{\"name\":\"exec_command\"}</tool_call>\n</arg_value:abcd1234>";
        let write_raw = serde_json::json!({
            "reply": "写入模板",
            "tool_call": {
                "tool": "write_file",
                "remote_path": "/tmp/prompt.txt",
                "content": content
            }
        })
        .to_string();
        let recovered = recover_text_tools(&write_raw).unwrap();
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::WriteFile { content: got, .. } if got == content)
        );

        // Even when a trailing special token leaks outside the JSON, string contents stay intact.
        let polluted = format!("{}</arg_value:6124c78e></tool_call:6124c78e>", &raw[..raw.len() - 1]);
        let recovered = recover_text_tools(&polluted).unwrap();
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::ExecCommand { command, .. } if command == cmd)
        );
    }

    #[test]
    fn only_closes_brackets_when_trailing_special_token_was_stripped() {
        let unclosed = r#"{"reply":"写文件","tool_call":{"tool":"write_file","remote_path":"/etc/app.conf","content":"abc""#;
        assert!(recover_text_tools(unclosed).is_none());
        assert!(needs_api_format_retry(unclosed));

        let polluted = format!("{unclosed}</arg_value:6124c78e></tool_call:6124c78e>");
        let recovered = recover_text_tools(&polluted).unwrap();
        assert_eq!(recovered.text, "写文件");
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::WriteFile { remote_path, content, .. } if remote_path == "/etc/app.conf" && content == "abc")
        );
    }

    #[test]
    fn supports_openai_function_wrapper_and_guards_bare_check_server() {
        let openai = r#"{"tool_calls":[{"id":"call_1","type":"function","function":{"name":"exec_command","arguments":"{\"command\":\"pwd\"}"}}]}"#;
        let recovered = recover_text_tools(openai).unwrap();
        assert_eq!(recovered.tool_calls.len(), 1);
        assert!(recovered.tool_calls[0].native.is_none());
        assert!(
            matches!(&recovered.tool_calls[0].call, super::super::AiToolCall::ExecCommand { command, .. } if command == "pwd")
        );

        let bare_data = r#"{"name":"check_server","status":"ok","port":8080}"#;
        assert!(recover_text_tools(bare_data).is_none());
        assert!(!needs_api_format_retry(bare_data));

        assert_eq!(
            recover_text_tools(r#"<tool_call>{"name":"check_server"}</tool_call>"#)
                .unwrap()
                .tool_calls
                .len(),
            1
        );
        assert_eq!(
            recover_text_tools(r#"{"name":"check_server","arguments":{}}"#)
                .unwrap()
                .tool_calls
                .len(),
            1
        );
    }

    #[test]
    fn known_tools_matches_openai_tool_definitions() {
        let mut defined: Vec<String> = crate::ai::tools::openai_tool_definitions(true, true)
            .into_iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let mut known: Vec<String> = KNOWN_TOOLS.iter().map(|s| (*s).to_owned()).collect();
        defined.sort();
        known.sort();
        assert_eq!(defined, known);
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

        let long_cn_truncated = "{\"reply\":\"我先完整检查一下当前主机上的配置文件内容以及服务运行状态\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"Get-Content 'C:\\U";
        assert!(needs_api_format_retry(long_cn_truncated));

        let unclosed_fence = "```json\n{\"reply\":\"读配置\",\"tool_call\":{\"tool\":\"exec_command\",\"command\":\"Get-Content 'C:\\U";
        assert!(needs_api_format_retry(unclosed_fence));

        assert!(!needs_api_format_retry(
            "说明：<tool_call> 标签里一般会出现 \"exec_command\"，这里只是文档说明。"
        ));
        assert!(!needs_api_format_retry("<tool_call>exec_command 示例说明</tool_call>"));
        assert!(needs_api_format_retry(
            "<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"command\":\"Get-Content"
        ));
    }
}
