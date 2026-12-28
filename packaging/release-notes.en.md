### AI panel opening and live permission enforcement

- Opening the AI panel now scrolls to the latest message and restores auto-follow, so refocusing never lands on an older part of the conversation.
- The permission capsule, privilege escalation, and production guard below the composer reflect the policy actually enforced by the active run. Changing settings mid-task syncs the live execution policy; switching to read-only Q&A or disabling privilege escalation withdraws stale approval cards and clears queued tools and temporary grants.
- Recovery after an ordinary script failure or timeout, replanning, or steering keeps the permission mode you selected and only clears temporary task grants, instead of silently downgrading to Strict or Read-only.

### AI tool validation and failure classification

- Distinguishes preflight rejections from remote execution failures: validation, approval-binding, and unavailable channel or identity errors that never dispatched a command no longer trigger change review, and read-only failures are not treated as uncertain writes.
- Validates `switch_action_id` against the host's available privilege actions; missing, stale, or invented IDs are reported back to the model without pausing the task. Execution tools are refused in read-only Q&A or when privilege escalation is disabled, and tool definitions state the restriction.
- Tells the model the current SSH login user and available `switch_user` actions to avoid unnecessary identity switches when already logged in as root; updated replanning copy, guides, and regression tests.
