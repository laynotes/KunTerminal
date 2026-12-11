# 03 - AI 模块 Rust 迁移说明（M5）

## 1. 结论

旧 `backend/ai` 共约 1880 行 Go，本质是编排层，不含本地模型权重推理：

- Provider 适配：OpenAI Chat Completions、本地 CLI（`codex` / `claude` / `gemini` / `ollama`）。
- Prompt 拼装：系统指令、用户上下文、知识片段、Server Memory、图片引用。
- 输出解析：AI 回复、文件 patch、任务计划 JSON。
- Skill / Agent 注册表与 Playbook 模板。
- 关键词知识检索与敏感信息脱敏。

按 Terminal-First 路线，AI 模块安排在 **M5** 落地：可先放入 `kun-core::ai`（后续按需独立为 `kun-ai` crate），彻底消除 Go sidecar。

## 2. 源文件到 Rust 模块

| Go 文件 | 行数 | Rust 模块 | 内容 |
|---|---:|---|---|
| `backend/ai/service.go` | 1083 | `provider.rs` / `local_cli.rs` / `openai.rs` / `prompt.rs` / `parser.rs` | 主服务、Provider 归一化、本地 CLI、OpenAI HTTP、Prompt、解析 |
| `backend/ai/skill_registry.go` | 409 | `skill_registry.rs` | Agent/Skill 定义、内置技能、自定义技能合并 |
| `backend/ai/task_plan.go` | 54 | `task_plan.rs` | 任务计划 JSON 解析 |
| `backend/ai/knowledge.go` | 66 | `knowledge.rs` | 关键词检索与片段裁剪 |
| `backend/ai/redaction.go` | 31 | `redaction.rs` | 正则脱敏 |
| `backend/ai/patch.go` | 26 | `patch.rs` | `patches` JSON 解析 |
| `backend/ai/playbook_templates.go` | 14 | `playbook.rs` | 6 个剧本模板 |
| `backend/app_ai_tasks.go` | 931 | `task_runner.rs` | 多步骤任务执行、风险评估、`waiting_confirm` 状态机与报告导出 |
| `backend/models/types.go` AI 部分 | ~240 | `kun-proto/src/models.rs` | 全部 AI 数据结构 |

## 3. 数据类型（显式兼容旧字段名）

`AIProviderSettings` 必须使用显式 `rename`（切勿直接依赖 `rename_all = "camelCase"`）：

```rust
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AIProviderSettings {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub local_command: String,
    #[serde(default, rename = "openAIBaseURL", alias = "openaiBaseUrl")]
    pub openai_base_url: String,
    #[serde(default, rename = "openAIAPIKey", alias = "openaiApiKey", skip_serializing_if = "Option::is_none")]
    pub openai_api_key: Option<String>,
    #[serde(default, rename = "openAIModel", alias = "openaiModel")]
    pub openai_model: String,
    #[serde(default, rename = "openAIModels", alias = "openaiModels")]
    pub openai_models: Vec<String>,
    #[serde(default, rename = "openAIMultiModal", alias = "openaiMultiModal")]
    pub openai_multi_modal: bool,
}
```

同样注意 `AIContextReference` 中的 `data_url` 必须标注 `#[serde(rename = "dataURL", alias = "dataUrl")]`。

## 4. 关键行为迁移与陷阱修正

### 4.1 Provider 归一化
- `mode` trim 后非 `"openai"` 一律降级为 `"local"`。
- `localCommand` 为空时探测本地可用 CLI（顺序：`codex` → `claude` → `gemini` → `ollama`），全部不可用则返回 `ollama run qwen2.5-coder:7b`。
- `openAIBaseURL` 去除尾部 `/`，为空时默认 `https://api.openai.com`。
- `openAIModel` 与 `openAIModels` 互相补全并保序去重去空。

### 4.2 本地 CLI 调用安全
Go 代码曾使用 `-p "$(cat)"` shell 片段。Rust 中严禁拼 shell 字符串：
- 使用独立参数 tokenizer 解析命令，按 `Command::new(program).args(args).stdin(Stdio::piped())` 直接传参并把 prompt 写入 `stdin`；
- 在 Tokio 下启用 `.kill_on_drop(true)`，确保用户取消任务或超过 **90 秒**超时后子进程立即回收，不留僵尸进程。

### 4.3 OpenAI 调用
- 请求：`POST {openAIBaseURL}/v1/chat/completions`，`reqwest` + `tokio::time::timeout(Duration::from_secs(90))`。
- 兼容 `choices[].message.content` 为纯字符串或内容数组（多模态支持 `image_url.data_url`）。

### 4.4 容错 JSON 解析与上下文获取
- `parse_task_plan_output` / `parse_ai_output` 保留 3 级容错：整串反序列化 → 截取首 `{` 到尾 `}` 反序列化 → 返回携带 `raw` 的 fallback。
- **架构优势**：Rust 版中 `kun-core` 自身持有终端历史与回放状态机，AI 编排可直接从 `SessionManager` 读取 `recentOutput`，无需再让前端把大段终端文本回传给后端。

### 4.5 脱敏规则（修复旧文档正则替换 Bug）
必须与旧版 `backend/ai/redaction.go` 严格一致：

| # | 正则表达式 | 替换字符串 | 说明 |
|---|---|---|---|
| 1 | `(?i)(password\|passwd\|passphrase\|secret\|token\|api[_-]?key)(\s*[:=]\s*)([^\s"'` + "`" + `]+)` | `${1}${2}[REDACTED]` | 保留键名与分隔符，替换值（第 3 捕获组） |
| 2 | `(?i)(authorization\s*:\s*bearer\s+)([^\s]+)` | `${1}[REDACTED]` | **严禁出现 `$2`**，第 2 组即为 Bearer token 本体 |
| 3 | `(?i)(private[_-]?key\s*[:=]\s*)(.+)` | `${1}[REDACTED]` | **严禁出现 `$2`**，第 2 组即为私钥内容本体 |

### 4.6 知识检索与 Playbook
- `RetrieveKnowledge` 按空格/标点切词计数，稳定降序，按 Unicode `char`（而非 UTF-8 字节）裁剪至 1200 字符。
- 保留 6 个内置 Playbook 模板：`java-startup-failed`、`disk-full`、`port-conflict`、`nginx-502`、`mysql-connect-failed`、`docker-container-abnormal`。

## 5. AI Task 完整状态机

必须包含旧 `backend/app_ai_tasks.go` 中的 **`waiting_confirm`** 安全节点（高危命令或需手动在终端执行的命令等待用户确认）：

```text
created/planning ──▶ running ──▶ summarizing ──▶ completed
                        │  ▲
     high-risk/manual   ▼  │ ContinueAITask (approve / skip / manual_done)
                  waiting_confirm
                        │
        pause / cancel  ▼
               paused / cancelled / failed
```

每次状态变更通过 `CoreEvent::AITaskUpdated`（及 started/completed/failed）推送给 UI，若任务被暂停或取消则立即中断步骤循环，不再下发任何后续命令。

## 6. 测试验收
- 逐项迁移旧 Go 单测：`service_test.go`、`patch_test.go`、`redaction_test.go`、`knowledge_test.go`、`playbook_templates_test.go`、`app_ai_tasks_test.go`。
- 补充测试：本地 CLI 参数改写表驱动测试、90 秒超时与取消、`waiting_confirm` 审批/跳过/手动完成、非法 UTF-8 清理与边界截断。
