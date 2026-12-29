use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::body::Frame;
use serde_json::json;

use super::*;

// A local HTTP body with deterministic packet boundaries and read failures.
struct Frames(std::vec::IntoIter<io::Result<Bytes>>);

impl Body for Frames {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Poll::Ready(self.0.next().map(|item| item.map(Frame::data)))
    }
}

fn response(chunks: Vec<io::Result<Bytes>>) -> Response<Frames> {
    Response::new(Frames(chunks.into_iter()))
}

fn delta(data: Value) -> String {
    format!("data: {}\r\n\r\n", json!({"choices": [{"delta": data}]}))
}

fn dropped() -> io::Result<Bytes> {
    Err(io::Error::other("untrusted transport detail"))
}

#[tokio::test]
async fn accepts_expensive_sse_envelopes_but_stops_at_done() {
    let event = delta(json!({"content":"你","reasoning_content":"a".repeat(2048)}));
    let bytes = Bytes::from(format!(
        "{}data: {{\"usage\":{{\"total_tokens\":42}}}}\n\ndata: [DONE]\n\n",
        event.repeat(550)
    ));
    assert!(bytes.len() > RESPONSE_LIMIT);
    let mut chunks = vec![Ok(Bytes::from_static(b": keep-alive\n\n"))];
    let mid = bytes.iter().position(|b| *b >= 128).unwrap() + 1;
    chunks.extend([Ok(bytes.slice(..mid)), Ok(bytes.slice(mid..)), dropped()]);
    let (tx, rx) = async_channel::unbounded();
    let reply = read(response(chunks), &AiApiProvider::default(), Some(&tx), false)
        .await
        .unwrap();
    assert_eq!(reply.text, "你".repeat(550));
    assert_eq!(reply.usage.unwrap().total_tokens, 42);
    assert!(matches!(rx.try_recv(), Ok(StreamEvent::Delta(s)) if s == "你"));
}

#[tokio::test]
async fn reads_json_without_a_content_type_beyond_the_old_fallback_cutoff() {
    // An escaped JSON value is much larger on the wire than after decoding.
    let text = "a\n".repeat(RESPONSE_LIMIT / 2);
    let body = json!({"choices":[{"message":{"content":text}}]}).to_string();
    assert!(body.len() > RESPONSE_LIMIT);
    let bytes = Bytes::from(body);
    let body = response(vec![
        Ok(Bytes::from_static(b" \n")),
        Ok(bytes.slice(..8)),
        Ok(bytes.slice(8..)),
    ]);
    let (tx, _) = async_channel::unbounded();
    let reply = read(body, &AiApiProvider::default(), Some(&tx), false)
        .await
        .unwrap();
    assert_eq!(reply.text, text);
}

#[tokio::test]
async fn content_tool_and_wire_limits_have_distinct_errors() {
    let api = AiApiProvider::default();
    let content = "x".repeat(RESPONSE_LIMIT);
    let a = delta(json!({"content":content}));
    let b = delta(
        json!({"tool_calls":[{"index":0,"function":{"name":"exec_command","arguments":"{}"}}]}),
    );
    let err = read(response(vec![Ok(a.into()), Ok(b.into())]), &api, None, false)
        .await
        .unwrap_err();
    assert!(err.to_string().ends_with(CONTENT_TOO_LARGE));
    let plain = json!({"choices":[{"message":{"content":format!("{content}x")}}]});
    let err = read(response(vec![Ok(plain.to_string().into())]), &api, None, false)
        .await
        .unwrap_err();
    assert!(err.to_string().ends_with(CONTENT_TOO_LARGE));
    let too_big = Bytes::from(format!("{{{}", " ".repeat(JSON_LIMIT)));
    let err = read(response(vec![Ok(too_big)]), &api, None, false)
        .await
        .unwrap_err();
    assert!(err.to_string().ends_with(JSON_TOO_LARGE));
    let heartbeat = Bytes::from(format!(":{}\n", " ".repeat(1024 * 1024)));
    let err = read(response((0..32).map(|_| Ok(heartbeat.clone())).collect()),
        &api,
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().ends_with(STREAM_TOO_LARGE));
}

#[tokio::test]
async fn length_stop_preserves_redacted_text_but_returns_no_tool() {
    let message = json!({"content":"partial password=secret", "tool_calls":[{"function":{"name":"list_files","arguments":"{\"path\":\"/\"}"}}]});
    for body in [
        json!({"choices":[{"message":message,"finish_reason":"length"}]}).to_string(),
        format!(
            "data: {}\n\ndata: [DONE]\n",
            json!({"choices":[{"delta":message,"finish_reason":"length"}]})
        ),
    ] {
        let (tx, rx) = async_channel::unbounded();
        let err = read(
            response(vec![Ok(body.into())]),
            &AiApiProvider::default(),
            Some(&tx),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().ends_with(LENGTH));
        assert!(
            matches!(rx.try_recv(),Ok(StreamEvent::Delta(s)) if s.contains("partial") && !s.contains("secret"))
        );
    }
}

#[tokio::test]
async fn interruptions_and_partial_tools_are_never_executed() {
    let api = AiApiProvider::default();
    let tool = delta(
        json!({"tool_calls":[{"index":0,"function":{"name":"list_files","arguments":"{\"path\":\"/\"}"}}]}),
    );
    for (body, why) in [
        (
            response(vec![Ok(format!(
                "{tool}data: {{\"error\":{{\"message\":\"untrusted\"}}}}\n\n"
            )
            .into())]),
            PROVIDER_ERROR,
        ),
        (
            response(vec![Ok(
                json!({"choices":[{"finish_reason":"content_filter"}]})
                    .to_string()
                    .into(),
            )]),
            FILTERED,
        ),
        (
            response(vec![Ok(tool.clone().into()), dropped()]),
            INTERRUPTED,
        ),
        (response(vec![Ok(tool.clone().into())]), INCOMPLETE),
        (
            response(vec![Ok(
                format!("{tool}data: malformed\ndata: [DONE]").into()
            )]),
            INVALID,
        ),
        (
            response(vec![Ok(format!(
                "{}data: [DONE]",
                delta(json!({"tool_calls":[{"function":{"name":"read_file","arguments":"{"}}]}))
            )
            .into())]),
            INCOMPLETE,
        ),
    ] {
        let error = read(body, &api, None, false).await.unwrap_err().to_string();
        assert!(error.ends_with(why), "{error}");
        assert!(!error.contains("untrusted"));
    }
    let done = response(vec![Ok(format!("{tool}data: [DONE]").into())]);
    let reply = read(done, &api, None, false).await.unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
}

#[tokio::test]
async fn failed_http_status_remains_visible_even_if_the_error_body_is_unreadable() {
    let api = AiApiProvider {
        api_key: "sensitive".into(),
        ..Default::default()
    };
    for mut reply in [
        response(vec![dropped()]),
        response(vec![Ok(Bytes::from("x".repeat(RESPONSE_LIMIT + 1)))]),
        response(vec![Ok(json!({"error":{"message":"echo sensitive"}})
            .to_string()
            .into())]),
    ] {
        *reply.status_mut() = hyper::StatusCode::TOO_MANY_REQUESTS;
        let error = read(reply, &api, None, false).await.unwrap_err().to_string();
        assert!(error.contains("HTTP 429"));
        assert!(!error.contains("sensitive") && !error.contains("untrusted"));
    }
}

async fn decode(body: String) -> Result<Reply, CoreError> {
    decode_with_tools(body, false).await
}

async fn decode_with_tools(body: String, enable_tools: bool) -> Result<Reply, CoreError> {
    read(
        response(vec![Ok(body.into())]),
        &AiApiProvider::default(),
        None,
        enable_tools,
    )
    .await
}

#[tokio::test]
async fn plan_titles_are_display_only_in_streamed_and_json_tool_requests() {
    let call = json!({
        "id":"sample",
        "type":"function",
        "function":{
            "name":"list_files",
            "arguments":json!({"path":"/tmp","remaining_steps":["核对配置","服务状态",null]}).to_string()
        }
    });
    let message = json!({"tool_calls":[call]});
    for body in [
        json!({"choices":[{"message":message}]}).to_string(),
        format!("{}data: [DONE]\n", delta(message)),
    ] {
        let reply = decode(body).await.unwrap();
        assert_eq!(reply.tool_calls.len(), 1);
        let request = &reply.tool_calls[0];
        assert_eq!(request.remaining_steps, ["核对配置", "服务状态"]);
        assert_eq!(request.call.summary(), "list_files /tmp");
        assert!(
            !request
                .native
                .as_ref()
                .unwrap()
                .arguments
                .contains("remaining_steps")
        );
    }
}

#[tokio::test]
async fn json_in_api_content_is_always_display_text_even_next_to_native_calls() {
    let example = json!({
        "reply":"example",
        "commands":[{"command":"pwd"}],
        "tool_call":{"tool":"exec_command","command":"pwd"}
    })
    .to_string();
    for text in [example.clone(), format!("示例 {example}\n")] {
        let body = json!({"choices":[{"message":{"content":text}}]});
        let answer = decode(body.to_string()).await.unwrap();
        assert_eq!(answer.text, text);
        assert!(answer.tool_calls.is_empty() && answer.commands.is_empty());
    }
    let both = json!({
        "content":format!("{example}\npassword=secret"),
        "tool_calls":[{"function":{"name":"exec_command","arguments":r#"{"command":"pwd"}"#}}]
    });
    let answer = decode(format!("{}data: [DONE]\n", delta(both)))
        .await
        .unwrap();
    assert!(answer.text.contains(&example) && !answer.text.contains("secret"));
    assert!(answer.commands.is_empty());
    assert_eq!(answer.tool_calls.len(), 1);
}

#[tokio::test]
async fn recovers_standalone_and_special_token_polluted_tool_envelopes_when_tools_enabled() {
    // Exact pattern from hy4.1-flash via a gateway leaking chat-template tokens.
    let envelope = r#"{"reply":"先核对配置再修改","tool_call":{"tool":"exec_command","command":"Get-Content -Raw 'C:\\Users\\layco\\.claude\\settings.json'","reason":"读取配置"},"remaining_steps":["写入配置","验证生效"]}"#;
    // Drop the trailing `]}` and append leaked chat-template tokens.
    let truncated = format!(
        "{}{}",
        &envelope[..envelope.len() - 2],
        "</arg_value:6124c78e></tool_call:6124c78e>tool_calls:6124c78e>"
    );

    for text in [envelope.to_owned(), truncated, format!("<tool_call>\n{envelope}\n</tool_call>")] {
        let non_stream = json!({"choices":[{"message":{"content":text}}]}).to_string();
        let answer = decode_with_tools(non_stream, true).await.unwrap();
        assert_eq!(answer.text, "先核对配置再修改");
        assert_eq!(answer.tool_calls.len(), 1);
        assert!(answer.tool_calls[0].native.is_none());
        assert_eq!(answer.tool_calls[0].remaining_steps, ["写入配置", "验证生效"]);
        assert!(
            matches!(&answer.tool_calls[0].call, crate::ai::AiToolCall::ExecCommand { command, .. } if command == r#"Get-Content -Raw 'C:\Users\layco\.claude\settings.json'"#)
        );

        let mid = text.floor_char_boundary(text.len() / 2);
        let stream = format!(
            "{}{}data: [DONE]\n\n",
            delta(json!({"content": &text[..mid]})),
            delta(json!({"content": &text[mid..], "finish_reason": "stop"})),
        );
        let (tx, rx) = async_channel::unbounded();
        let streamed = read(
            response(vec![Ok(stream.into())]),
            &AiApiProvider::default(),
            Some(&tx),
            true,
        )
        .await
        .unwrap();
        assert_eq!(streamed.text, "先核对配置再修改");
        assert_eq!(streamed.tool_calls.len(), 1);
        // Raw JSON / leaked special-token deltas must not flash in the chat stream.
        assert!(rx.try_recv().is_err());
    }

    // Normal text replies (including those starting with `<` or non-json fences)
    // still flush every held character intact.
    for normal in ["<p>hello</p>", "```sh\necho hi\n```"] {
        let mid = normal.floor_char_boundary(normal.len() / 2).max(1);
        let stream = format!(
            "{}{}data: [DONE]\n\n",
            delta(json!({"content": &normal[..mid]})),
            delta(json!({"content": &normal[mid..], "finish_reason": "stop"})),
        );
        let (tx, rx) = async_channel::unbounded();
        let reply = read(
            response(vec![Ok(stream.into())]),
            &AiApiProvider::default(),
            Some(&tx),
            true,
        )
        .await
        .unwrap();
        assert_eq!(reply.text, normal);
        let mut emitted = String::new();
        while let Ok(StreamEvent::Delta(chunk)) = rx.try_recv() {
            emitted.push_str(&chunk);
        }
        assert_eq!(emitted, normal);
    }
}

#[tokio::test]
async fn never_recovers_prose_examples_or_overrides_native_calls() {
    let envelope = r#"{"reply":"x","tool_call":{"tool":"exec_command","command":"pwd"}}"#;
    for text in [
        format!("示例写法是 {envelope}"),
        format!("{envelope}\n补充说明"),
    ] {
        let body = json!({"choices":[{"message":{"content":text}}]}).to_string();
        let answer = decode_with_tools(body, true).await.unwrap();
        assert!(answer.tool_calls.is_empty(), "{text}");
        assert!(answer.text.contains(envelope));
    }

    // Fenced standalone envelope is accepted, prose + envelope is not.
    let fenced = format!("```json\n{envelope}\n```");
    let body = json!({"choices":[{"message":{"content":fenced}}]}).to_string();
    assert_eq!(decode_with_tools(body, true).await.unwrap().tool_calls.len(), 1);

    // Native protocol tool_calls always win and content stays display-only.
    let both = json!({
        "content": envelope,
        "tool_calls":[{"id":"native-1","function":{"name":"exec_command","arguments":r#"{"command":"whoami"}"#}}]
    });
    let answer = decode_with_tools(format!("{}data: [DONE]\n", delta(both)), true)
        .await
        .unwrap();
    assert_eq!(answer.text, envelope);
    assert_eq!(answer.tool_calls.len(), 1);
    assert!(answer.tool_calls[0].native.is_some());
}

#[tokio::test]
async fn legacy_function_call_and_parallel_tool_fragments_are_reassembled() {
    let call = json!({"name":"list_files","arguments":r#"{"path":"/tmp"}"#});
    let legacy =
        json!({"choices":[{"message":{"function_call":call},"finish_reason":"function_call"}]});
    let answer = decode(legacy.to_string()).await.unwrap();
    assert_eq!(answer.tool_calls[0].call.summary(), "list_files /tmp");
    let legacy_stream = [
        delta(json!({"function_call":{"name":"list_","arguments":"{\"path\":"}})),
        delta(json!({"function_call":{"name":"files","arguments":"\"/tmp\"}"}})),
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"function_call\"}]}\n".into(),
    ]
    .concat();
    assert_eq!(
        decode(legacy_stream).await.unwrap().tool_calls,
        answer.tool_calls
    );

    let stream=[
        delta(json!({"tool_calls":[
            {"index":1,"id":"B","type":"function","function":{"name":"exec_","arguments":"{\"command\":"}},
            {"index":0,"id":"A","type":"function","function":call}
        ]})),
        delta(json!({"tool_calls":[{"index":1,"function":{"name":"command","arguments":"\"pwd\"}"}}]})),
        "data: [DONE]\n".into()
    ].concat();
    let answer = decode(stream).await.unwrap();
    assert_eq!(answer.tool_calls.len(), 2);
    assert_eq!(answer.tool_calls[0].call.summary(), "list_files /tmp");
    assert_eq!(answer.tool_calls[1].call.summary(), "pwd");
    // Both results go back with their own IDs, including a rejected action.
    let history = answer
        .tool_calls
        .into_iter()
        .zip(["listed", "rejected"])
        .map(|(request, output)| crate::ai::Message {
            role: "tool".into(),
            content: output.into(),
            native_call: request.native,
        })
        .collect();
    let messages = crate::ai::model_messages(
        crate::ai::ChatRequest {
            history,
            enable_tools: true,
            ..Default::default()
        },
        true,
    );
    for (n, id, name, result) in [
        (1, "A", "list_files", "listed"),
        (3, "B", "exec_command", "rejected"),
    ] {
        assert_eq!(messages[n]["role"], "assistant");
        assert_eq!(messages[n]["tool_calls"][0]["id"], id);
        assert_eq!(messages[n]["tool_calls"][0]["function"]["name"], name);
        assert_eq!(messages[n + 1]["role"], "tool");
        assert_eq!(messages[n + 1]["tool_call_id"], id);
        assert_eq!(messages[n + 1]["content"], result);
    }
}

#[tokio::test]
async fn conflicting_or_malformed_fragments_reject_the_entire_batch() {
    let call = json!({"name":"check_server","arguments":"{}"});
    let first = delta(json!({"tool_calls":[{"index":0,"id":"A","function":call}]}));
    for invalid in [
        json!({"function_call":call}),
        json!({"tool_calls":[{"index":1,"id":"A","function":call}]}),
        json!({"tool_calls":[{"index":0,"id":"B","function":{"arguments":""}}]}),
        json!({"tool_calls":[{"index":0,"function":{"arguments":false}}]}),
        json!({"tool_calls":[{"index":1,"function":{"name":"check_server","arguments":"null"}}]}),
        json!({"tool_calls":[{"index":1,"type":"custom","function":call}]}),
        json!({"tool_calls":{}}),
    ] {
        let body = format!("{first}{}data: [DONE]\n", delta(invalid));
        assert!(decode(body).await.is_err());
    }
    let missing =
        json!({"choices":[{"message":{"content":"incomplete"},"finish_reason":"tool_calls"}]});
    assert!(decode(missing.to_string()).await.is_err());
}

#[tokio::test]
async fn accepts_compatible_gateway_finish_reasons_and_usage_eof() {
    for reason in ["STOP", "end_turn", "eos", "completed"] {
        let body = format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":"hello"},"finish_reason":reason}]})
        );
        let reply = decode(body).await.unwrap();
        assert_eq!(reply.text, "hello", "reason={reason}");
    }

    // Intermediate string "null" finish_reason followed by "stop"
    let null_then_stop = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({"choices":[{"delta":{"content":"hi "},"finish_reason":"null"}]}),
        json!({"choices":[{"delta":{"content":"there"},"finish_reason":"stop"}]})
    );
    assert_eq!(decode(null_then_stop).await.unwrap().text, "hi there");

    // Non-standard length / safety labels
    let max_tokens = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"content":"cut"},"finish_reason":"max_tokens"}]})
    );
    assert!(
        decode(max_tokens)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(LENGTH)
    );
    let safety = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{},"finish_reason":"SAFETY"}]})
    );
    assert!(
        decode(safety)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(FILTERED)
    );

    // Lowercase [done]
    let lower_done = format!("{}data: [done]\n\n", delta(json!({"content":"ok"})));
    assert_eq!(decode(lower_done).await.unwrap().text, "ok");

    // Text-only stream ending with standalone trailing usage chunk and clean EOF succeeds
    let usage_eof = format!(
        "{}data: {}\n\n",
        delta(json!({"content":"I am Kimi."})),
        json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":14}})
    );
    let reply = decode(usage_eof).await.unwrap();
    assert_eq!(reply.text, "I am Kimi.");
    assert_eq!(reply.usage.unwrap().total_tokens, 14);

    // Inline usage attached to a content delta without [DONE], finish_reason, or trailing usage still fails
    let inline_usage_eof = format!(
        "data: {}\n\n",
        json!({
            "choices": [{"delta": {"content": "需要我继"}}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}
        })
    );
    assert!(
        decode(inline_usage_eof)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(INCOMPLETE)
    );

    // True mid-sentence truncation (no finish_reason, no [DONE], no usage) still fails
    let truncated = delta(json!({"content":"需要我继"}));
    assert!(
        decode(truncated)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(INCOMPLETE)
    );
}

#[tokio::test]
async fn tolerates_gateway_spurious_stop_and_empty_function_call_stub() {
    // Some OpenAI-compatible proxies (e.g. Hunyuan/Go gateways) stamp
    // finish_reason="stop" on every intermediate chunk and emit a zero-value
    // function_call={"name":"","arguments":""} stub on the final summary chunk.
    let text_stream = [
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"role":"assistant","content":"","reasoning_content":"思考","function_call":null,"tool_calls":[]},"finish_reason":"stop"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":"你好，很高兴见到你。","function_call":null,"tool_calls":[]},"finish_reason":"stop"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"role":"assistant","content":"","function_call":{"name":"","arguments":""},"tool_calls":[]},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}})
        ),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let reply = decode(text_stream).await.unwrap();
    assert_eq!(reply.text, "你好，很高兴见到你。");
    assert!(reply.tool_calls.is_empty());
    assert_eq!(reply.usage.unwrap().total_tokens, 15);

    // Tool call stream with spurious finish_reason="stop" on intermediate chunks,
    // empty type="", and a trailing zero-value function_call stub alongside finish_reason="tool_calls".
    let tool_stream = [
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"role":"assistant","content":"","reasoning_content":"准备调用","function_call":null,"tool_calls":[]},"finish_reason":"stop"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":"","function_call":null,"tool_calls":[{"index":0,"id":"chatcmpl-tool-1","type":"function","function":{"name":"exec_command","arguments":""}}]},"finish_reason":"stop"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"content":"","function_call":null,"tool_calls":[{"index":0,"type":"","function":{"name":"","arguments":"{\"command\":\"pwd\",\"reason\":\"查看目录\"}"}}]},"finish_reason":"stop"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"role":"assistant","content":"","function_call":{"name":"","arguments":""},"tool_calls":[]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":20,"completion_tokens":8,"total_tokens":28}})
        ),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let reply = decode(tool_stream).await.unwrap();
    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].call.summary(), "pwd");
    assert_eq!(reply.usage.unwrap().total_tokens, 28);

    // Real tool calls arriving after a terminal finish_reason="tool_calls" still fail closed.
    let late_tool = [
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"A","type":"function","function":{"name":"exec_command","arguments":"{\"command\":\"pwd\"}"}}]},"finish_reason":"tool_calls"}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"tool_calls":[{"index":1,"id":"B","type":"function","function":{"name":"exec_command","arguments":"{\"command\":\"id\"}"}}]}}]})
        ),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    assert!(
        decode(late_tool)
            .await
            .unwrap_err()
            .to_string()
            .ends_with(INVALID)
    );
}
