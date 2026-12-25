//! Local CLIs are model transports. Only KunTerminal may approve and run a proposal.
use super::{
    ChatRequest, CoreError, LocalCli, ai_error, configure_local_cli_command, safe_cli_cwd,
};
use crate::ai::tools::openai_tool_definitions;
use serde::Deserialize;
use serde_json::Value;
use std::{process::Stdio, time::Duration};
use tokio::process::Command;

pub(super) fn describe(request: &mut ChatRequest) {
    let text = &mut request.instructions;
    text.push_str("\nAnalyze only the inputs and attachments supplied by KunTerminal. Do not run a shell, SSH, MCP, native CLI tools or external actions yourself. Never claim that an operation ran or was denied without an actual desktop observation.");
    if !request.enable_tools {
        text.push_str(
            " Answer directly from the provided information. Do not propose any tool calls.",
        );
        return;
    }
    text.push_str(r#"
If a host operation is needed, return ONLY one raw JSON object with a single tool_call. The very first character of your response MUST be `{` and the last character MUST be `}`. Do NOT output any greeting, explanation, commentary, or Markdown code fences before or after the JSON object—put any brief explanation strictly inside "reply". Example: {"reply":"Check the directory","tool_call":{"tool":"exec_command","command":"pwd","reason":"Check the directory"}}. Put arguments directly in tool_call next to tool, not nested in arguments. Do not emit code fences. KunTerminal handles policy, approval and execution. Wait for its tool observation before any further step. Otherwise give a direct answer in the user's language without any tool_call JSON.
Available desktop tools (name and JSON parameter schema):"#);
    text.push_str("\nremaining_steps: ");
    text.push_str(crate::ai::ToolRequest::PLAN_HINT);
    for tool in openai_tool_definitions(
        request.allow_privilege_escalation,
        request.has_ssh_connection,
    ) {
        let function = &tool["function"];
        let mut params = function["parameters"].clone();
        if let Some(fields) = params["properties"].as_object_mut() {
            for field in fields.values_mut().filter_map(Value::as_object_mut) {
                field.remove("description");
            }
        }
        text.push('\n');
        text.push_str(function["name"].as_str().expect("internal function name"));
        text.push(' ');
        text.push_str(&params.to_string());
    }
}

const ISOLATION_ERROR: &str = "无法隔离 Codex 的本地工具，请检查 CLI 版本或切换模型。";

#[derive(Deserialize)]
struct Server {
    name: String,
}

fn overrides(list: &[u8]) -> Result<Vec<String>, CoreError> {
    // Do not log the catalog, which can contain credentials, even on error.
    let servers: Vec<Server> =
        serde_json::from_slice(list).map_err(|_| ai_error(ISOLATION_ERROR))?;
    let mut args = Vec::new();
    for key in [
        "features.shell_tool=false",
        "features.apps=false",
        "features.plugins=false",
        "web_search=\"disabled\"",
    ] {
        args.extend(["-c".into(), key.into()]);
    }
    for server in servers {
        if server.name.is_empty()
            || !server
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(ai_error(ISOLATION_ERROR));
        }
        args.extend([
            "-c".into(),
            format!("mcp_servers.{}.enabled=false", server.name),
        ]);
    }
    Ok(args)
}

// An empty mcp_servers={} is merged with existing entries by Codex. Disable
// each by name instead. Ignoring the whole config could redirect requests away
// from a custom API gateway. This runs only for actual submissions, not discovery.
pub(super) async fn isolate_codex(cli: &mut LocalCli) -> Result<(), CoreError> {
    let mut query = Command::new(&cli.executable);
    configure_local_cli_command(&mut query, &cli.executable);
    if let Some(dir) = safe_cli_cwd() {
        query.current_dir(dir);
    }
    query
        .args(["mcp", "list", "--json"])
        .env("PATH", &cli.path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), query.output())
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|v| v.status.success())
        .ok_or_else(|| ai_error(ISOLATION_ERROR))?;
    // prepare_arguments_with_options always puts "exec" or "e" first.
    cli.arguments.splice(1..1, overrides(&output.stdout)?);
    Ok(())
}

const KNOWN_CLI_TOOLS: &[&str] = &[
    "exec_command",
    "read_file",
    "write_file",
    "list_files",
    "check_server",
    "propose_memory",
];
const MAX_CANDIDATE_JSON_STARTS: usize = 64;
const MAX_RETRY_EXCERPT_BYTES: usize = 4096;

fn is_known_tool_object(value: &Value) -> bool {
    value
        .get("tool")
        .and_then(Value::as_str)
        .is_some_and(|name| KNOWN_CLI_TOOLS.contains(&name))
}

fn looks_like_tool_proposal(value: &Value) -> bool {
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
        && calls.len() <= 8
        && calls.iter().all(is_known_tool_object)
    {
        return true;
    }
    false
}

/// Detect a local CLI reply that attempted a desktop `tool_call` but violated
/// the strict standalone-JSON contract (for example by prepending prose,
/// wrapping in Markdown code fences, or nesting `arguments`).
///
/// KunTerminal intentionally never executes non-standalone JSON directly; this
/// detector is used solely to trigger one automatic format-correction retry.
pub(super) fn needs_tool_format_retry(body: &str) -> bool {
    if !crate::ai::parse_reply(body).tool_calls.is_empty() {
        return false;
    }
    let trimmed = body.trim();
    let Some(last_marker) = trimmed
        .rfind("\"tool_call\"")
        .max(trimmed.rfind("\"tool_calls\""))
    else {
        return false;
    };
    // Inspect up to MAX_CANDIDATE_JSON_STARTS `{` offsets before the marker,
    // scanning backwards so trailing JSON after long prose/logs is found fast.
    let mut checked = 0usize;
    for (idx, _) in trimmed[..last_marker].rmatch_indices('{') {
        if checked >= MAX_CANDIDATE_JSON_STARTS {
            break;
        }
        checked += 1;
        let mut stream = serde_json::Deserializer::from_str(&trimmed[idx..]).into_iter::<Value>();
        if let Some(Ok(val)) = stream.next()
            && looks_like_tool_proposal(&val)
        {
            return true;
        }
    }
    false
}

pub(super) fn format_retry_prompt(original_content: &str, malformed_reply: &str) -> String {
    let redacted = crate::ai::redact(malformed_reply.trim());
    let excerpt = if redacted.len() <= MAX_RETRY_EXCERPT_BYTES {
        redacted
    } else {
        let end = redacted.floor_char_boundary(MAX_RETRY_EXCERPT_BYTES);
        format!("{}…", &redacted[..end])
    };
    format!(
        "{original_content}\n\nassistant:\n{excerpt}\n\nuser:\n[Format Correction] Your previous response could not be parsed as a desktop tool call because text, Markdown code fences, or invalid nesting appeared around the tool_call JSON, so KunTerminal did not execute anything. If you want to run a desktop tool now, reply with ONLY ONE raw JSON object: the very first character MUST be `{{` and the last character MUST be `}}`, with NO text before or after and NO code fences. Put any explanation inside \"reply\", and put tool parameters directly inside \"tool_call\" next to \"tool\" (do not nest them in \"arguments\"). If no tool call is needed, answer directly in the user's language in plain text without any tool_call JSON."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_background_tools_list_files_and_only_allowed_hosts_get_elevation() {
        let mut request = ChatRequest {
            enable_tools: true,
            ..Default::default()
        };
        describe(&mut request);
        assert!(request.instructions.contains("exec_command"));
        assert!(request.instructions.contains("remaining_steps"));
        assert!(
            request
                .instructions
                .contains(crate::ai::ToolRequest::PLAN_HINT)
        );
        assert!(!request.instructions.contains("read_file"));
        assert!(!request.instructions.contains("switch_action_id"));
        let sample = request
            .instructions
            .split_once("Example: ")
            .unwrap()
            .1
            .split_once(". Put")
            .unwrap()
            .0;
        let parsed = crate::ai::parse_reply(sample);
        assert!(
            matches!(parsed.tool_calls.as_slice(), [crate::ai::ToolRequest {call: crate::ai::AiToolCall::ExecCommand{command,..}, native: None, ..}] if command=="pwd")
        );

        request.has_ssh_connection = true;
        request.allow_privilege_escalation = true;
        request.instructions.clear();
        describe(&mut request);
        assert!(request.instructions.contains("read_file"));
        assert!(request.instructions.contains("remote_path"));
        assert!(request.instructions.contains("switch_action_id"));
        request.enable_tools = false;
        request.instructions.clear();
        describe(&mut request);
        assert!(!request.instructions.contains("exec_command"));
        assert!(!request.instructions.contains("read_file"));
        assert!(!request.instructions.contains("remaining_steps"));
    }

    #[test]
    fn cli_plan_is_optional_bounded_and_never_executable() {
        let mut titles = vec![
            serde_json::json!("  检查服务  "),
            serde_json::json!({"tool":"exec_command","command":"ignored"}),
            serde_json::json!("\n伪造一行"),
            serde_json::json!("隐藏\u{202e}方向符"),
            serde_json::json!("   "),
            serde_json::json!("核对 token=fixture"),
            serde_json::json!("界".repeat(100)),
        ];
        titles.extend((0..30).map(|i| serde_json::json!(format!("步骤 {i}"))));
        let parsed = crate::ai::parse_reply(
            &serde_json::json!({
                "tool_call": {"tool":"exec_command","command":"pwd","remaining_steps":titles}
            })
            .to_string(),
        );
        assert_eq!(parsed.tool_calls.len(), 1);
        let call = &parsed.tool_calls[0];
        assert_eq!(call.call.summary(), "pwd");
        assert_eq!(call.remaining_steps.len(), 12);
        assert_eq!(call.remaining_steps[0], "检查服务");
        assert_eq!(call.remaining_steps[1], "核对 token=[REDACTED]");
        assert_eq!(call.remaining_steps[2], "界".repeat(96));
        assert_eq!(call.remaining_steps[3], "步骤 0");
    }

    #[test]
    fn codex_tool_overrides_do_not_include_server_configuration_or_credentials() {
        let args = overrides(
            br#"[{"name":"kunterminal","env":{"SECRET":"private"}},{"name":"other-cli"}]"#,
        )
        .unwrap();
        for setting in [
            "features.shell_tool=false",
            "mcp_servers.kunterminal.enabled=false",
            "mcp_servers.other-cli.enabled=false",
        ] {
            assert!(args.iter().any(|arg| arg == setting));
        }
        assert!(!args.join(" ").contains("private"));
        for bad in [r#"[{"name":"nested.key"}]"#, r#"[{"name":""}]"#, "private"] {
            assert!(
                !overrides(bad.as_bytes())
                    .unwrap_err()
                    .to_string()
                    .contains("private")
            );
        }
    }

    #[test]
    fn detects_malformed_cli_tool_proposals_without_making_them_executable() {
        let valid = r#"{"reply":"核对状态","tool_call":{"tool":"exec_command","command":"ss -lntp","reason":"检查端口"}}"#;
        assert!(!needs_tool_format_retry(valid));
        assert_eq!(crate::ai::parse_reply(valid).tool_calls.len(), 1);

        let mixed = format!(
            "加密服务（svc-tde）进程存在，我再用只读方式核对监听端口和日志。{valid}"
        );
        assert!(needs_tool_format_retry(&mixed));
        assert!(crate::ai::parse_reply(&mixed).tool_calls.is_empty());

        let fenced = format!("```json\n{valid}\n```");
        assert!(needs_tool_format_retry(&fenced));
        assert!(crate::ai::parse_reply(&fenced).tool_calls.is_empty());

        let nested_args = r#"{"reply":"检查","tool_call":{"tool":"exec_command","arguments":{"command":"pwd"}}}"#;
        assert!(needs_tool_format_retry(nested_args));
        assert!(crate::ai::parse_reply(nested_args).tool_calls.is_empty());

        let batch_mixed = r#"马上执行：{"reply":"批量检查","tool_calls":[{"tool":"exec_command","command":"pwd"}]}"#;
        assert!(needs_tool_format_retry(batch_mixed));
        assert!(crate::ai::parse_reply(batch_mixed).tool_calls.is_empty());

        for non_retry in [
            "加密服务运行正常，8099 端口已监听。",
            r#"{"reply":"说明文档","tool_call":{"tool":"unknown_tool","command":"pwd"}}"#,
            "日志里提到了 \"tool_call\" 字样，但没有 JSON。",
        ] {
            assert!(!needs_tool_format_retry(non_retry), "{non_retry}");
        }

        let prompt = format_retry_prompt("user:\nhello", "prefix password=secret {\"tool_call\":{\"tool\":\"exec_command\"}}");
        assert!(prompt.contains("[Format Correction]"));
        assert!(!prompt.contains("secret"));
    }
}
