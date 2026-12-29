### AI panel opening and live permission enforcement

- Opening the AI panel now scrolls to the latest message and restores auto-follow, so refocusing never lands on an older part of the conversation.
- The permission capsule, privilege escalation, and production guard below the composer reflect the policy actually enforced by the active run. Changing settings mid-task syncs the live execution policy; switching to read-only Q&A or disabling privilege escalation withdraws stale approval cards and clears queued tools and temporary grants.
- Recovery after an ordinary script failure or timeout, replanning, or steering keeps the permission mode you selected and only clears temporary task grants, instead of silently downgrading to Strict or Read-only.

### AI tool validation and failure classification

- Distinguishes preflight rejections from remote execution failures: validation, approval-binding, and unavailable channel or identity errors that never dispatched a command no longer trigger change review, and read-only failures are not treated as uncertain writes.
- Validates `switch_action_id` against the host's available privilege actions; missing, stale, or invented IDs are reported back to the model without pausing the task. Execution tools are refused in read-only Q&A or when privilege escalation is disabled, and tool definitions state the restriction.
- Tells the model the current SSH login user and available `switch_user` actions to avoid unnecessary identity switches when already logged in as root; updated replanning copy, guides, and regression tests.

### Text-emitted tool call recovery and format self-correction

- Supports models and gateways that serialize tool envelopes into message content (including leaked chat-template tokens such as `<tool_call>` and `</arg_value:...>`): when native `tool_calls` are absent, safely recovers standalone envelopes, multi-block `<tool_call>` tags, OpenAI `function` wrappers, and JSON-stringified arguments while preserving special-token literals inside command/file payloads, closing brackets only after trailing special-token stripping, and never executing prose examples.
- Gives unparseable, prose-wrapped, or truncated proposals one non-streaming format-correction retry via native tool calling with a redacted excerpt, falling back to the first reply on timeout or error; holds back tool-like JSON or tag prefixes during SSE streaming so raw envelopes never flash in chat.

### Background SSH output truncation and timeout recovery

- Background SSH `exec_command` (including privilege-switched runs) now truncates output beyond 64 KiB on UTF-8 boundaries and drains up to 16 MiB to collect the exit code instead of aborting with `ACTION_RESULT_UNKNOWN`, leaving MCP's strict semantics unchanged.
- Distinguishes 120-second execution timeouts and output caps from unknown transport errors, closes the remote channel, and preserves up to 16 KiB of redacted partial output; adds a recovery-only compound diagnostic script classifier so slow log scans or zero-match `grep` exit code `1` (including on production or elevated hosts) return to the model to narrow the query, alongside prompt guidance to inspect log sizes/timestamps before grepping rotated archives.
