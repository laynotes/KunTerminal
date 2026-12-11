# 02 - API、事件与持久化字段映射

> 策略说明：旧 React 前端已下线，因此**磁盘持久化 JSON（`config.json`）与 `.secret.key` 加密格式必须 100% 兼容**；而运行期 IPC 接口允许按新架构需求做更干净的拆分（如显式区分本地/SSH 会话与 Attach 订阅），不必受限于旧 Wails 胶水签名。

## 1. App 与配置（`kun-core`）

| 旧 Wails 方法 | Rust 核心 / IPC 方法 | 备注 |
|---|---|---|
| `AppInfo` | `AppInfo` | 返回版本、运行时、平台 |
| `NewWindow(connectionId, mode)` | UI 本地开窗 + `CreateLocalSession` / `Connect` | 窗口管理归 `kun-gpui`，不再由后端创建窗口 |
| `GetSettings` | `GetSettings` | 返回前必须经 `redact_settings` 脱敏 `openAIAPIKey` |
| `SaveSettings(settings)` | `SaveSettings { settings }` | 保留未修改的已加密 API Key，并发送 `SettingsUpdated` 事件 |
| `GetCommandState` | `GetCommandState` | 快捷命令分组、自定义命令、隐藏内置命令与折叠态 |
| `SaveCommandState(commands)` | `SaveCommandState { commands }` | 持久化命令面板配置 |

## 2. 连接与会话

| 旧 Wails 方法 | Rust 核心 / IPC 方法 | 备注 |
|---|---|---|
| `ListConnections` | `ListConnections` | 返回列表必须脱敏 `password` / `passphrase` |
| `SaveConnection(conn)` | `SaveConnection { connection }` | `enc:v1:` AES-256-GCM 加密保存，返回脱敏后对象 |
| `DeleteConnection(id)` | `DeleteConnection { id }` | 关闭关联会话并删除配置 |
| `TestConnection(conn)` | `TestConnection { connection }` | 自动回填已存密码/口令（`resolve_connection_secrets`） |
| `Connect(conn)` | `Connect { connection }` | 返回 `SessionInfo` |
| `RemoveKnownHost` / `AcceptKnownHost` | 同名方法 | 处理 `knownhosts` 冲突与未知主机指纹确认 |
| `Disconnect(sessionId)` | `Disconnect { session_id }` | 显式关闭会话（区别于关闭窗口触发 `DetachSession`） |
| `ListSessions` | `ListSessions` | UI 重连后恢复当前活跃会话 |
| `StartTerminal(sessionId, cols, rows)` | `CreateLocalSession { cols, rows }` / `StartTerminal { session_id, cols, rows }` | 去掉 `local-terminal` 魔法 ID 隐式创建逻辑；支持启动前 `pending_size` |
| *（新增）* | `AttachSession { session_id, after_seq }` / `DetachSession { session_id }` | **按需订阅**：仅向已挂载窗格的客户端推流，附带重连历史回放 |
| `TerminalInput(sessionId, data)` | 二进制帧 / `TerminalInput { session_id, data }` | 原始输入字节直接写入 PTY / SSH |
| `ResizeTerminal(sessionId, cols, rows)` | `ResizeTerminal { session_id, cols, rows }` | 同步更新 PTY 与记录大小 |
| `TerminalWrite(sessionId, input)` | `RunCommand { session_id, input }` | **一次性执行命令**，返回 `CommandExecutionOutput`（对应旧 `TerminalOutput`） |
| `TerminalRunVisible(sessionId, input)` | `RunVisibleCommand { session_id, input }` | AI 在可见终端中执行命令，支持取消 |

## 3. 本地与远程文件管理（M4）

| 旧 Wails 方法 | Rust 核心 / IPC 方法 | 备注 |
|---|---|---|
| `ListLocal` / `ListDrives` / `CreateLocalDir` / `DeleteLocal` / `PreviewDeleteLocal` / `DeleteLocalBatch` / `RenameLocal` / `CopyLocalFile` | 同名方法 | 本地文件系统操作 |
| `ListRemote` / `GetRemoteFileUser` / `SetRemoteFileUser` / `ReadRemoteFile` / `CreateRemoteDir` / `DeleteRemote` / `PreviewDeleteRemote` / `DeleteRemoteBatch` / `WriteRemoteFile` / `RenameRemote` | 同名方法 | SFTP 远端操作，保留 `SetRemoteFileUser` sudo 提权语义 |
| `Upload` / `Download` / `CopyRemoteToRemote` / `ListTransfers` / `CancelTransfer` | 同名方法 | 流式传输与取消 |

## 4. AI Chat / 配置 / Task（M5）

- Chat 与资产：`AIChat`、`DetectLocalAICommands`、`ListAIAgents`、`ListAISkills`、`ListAIPlaybookTemplates`、`ListCustomAISkills`、`SaveCustomAISkill`、`DeleteCustomAISkill`、`ListAIAuditRecords`、`ListAIKnowledgeDocuments`、`SaveAIKnowledgeDocument`、`GetAIServerMemory`、`SaveAIServerMemory`。
- Task 控制：`ListAITasks`、`GetAITask`、`StartAITask`、`ContinueAITask`、`PauseAITask`、`CancelAITask`、`ExportAITaskMarkdownReport`。

## 5. 持久化 JSON 兼容规则（关键陷阱修正）

旧 Go `backend/models/types.go` 中存在若干**不符合标准 `camelCase` 规则的字段名**，Rust `serde` 必须显式指定 `rename`（可加 `alias` 兼容）：

| Go 结构体与字段 | 实际磁盘 JSON 键名 | `rename_all = "camelCase"` 错误产物 | Rust `serde` 正确写法 |
|---|---|---|---|
| `AIProviderSettings.OpenAIBaseURL` | `openAIBaseURL` | `openaiBaseUrl` | `#[serde(rename = "openAIBaseURL", alias = "openaiBaseUrl")]` |
| `AIProviderSettings.OpenAIAPIKey` | `openAIAPIKey` | `openaiApiKey` | `#[serde(rename = "openAIAPIKey", alias = "openaiApiKey")]` |
| `AIProviderSettings.OpenAIModel` | `openAIModel` | `openaiModel` | `#[serde(rename = "openAIModel", alias = "openaiModel")]` |
| `AIProviderSettings.OpenAIModels` | `openAIModels` | `openaiModels` | `#[serde(rename = "openAIModels", alias = "openaiModels")]` |
| `AIProviderSettings.OpenAIMultiModal` | `openAIMultiModal` | `openaiMultiModal` | `#[serde(rename = "openAIMultiModal", alias = "openaiMultiModal")]` |
| `FileEntry.ModifiedAt` | `mtime` | `modifiedAt` | `#[serde(rename = "mtime", alias = "modifiedAt")]` |
| `AIContextReference.DataURL` | `dataURL` | `dataUrl` | `#[serde(rename = "dataURL", alias = "dataUrl")]` |

同时注意类型命名澄清：
- 旧 `models.TerminalOutput`（`{ input, output: Vec<String>, exitCode, cwd }`）在 Rust 中命名为 `CommandExecutionOutput`，专门用于 `RunCommand` 一次性返回，避免与交互式终端流混淆。

## 6. 密钥存储与脱敏规则

100% 沿用旧 `backend/config/secrets.go` 与 `store.go`：
1. **密文前缀**：`enc:v1:` + Base64(`12-byte random nonce || AES-256-GCM ciphertext+tag`)。
2. **密钥文件**：位于配置同目录 `.secret.key`（固定 32 字节，文件权限 `0600`）。
3. **返回脱敏**：返回 UI 的列表/配置均清空明文密码、口令与 API Key；真正连接或调用 AI 前由后端通过 `resolve_connection_secrets` / `resolve_ai_provider` 从存储回填。

## 7. 事件映射与 CoreEvent

| 旧 Wails 事件 | 新事件 / 帧 | 说明 |
|---|---|---|
| `terminal:data:<id>` | 二进制帧 `Frame::TerminalBytes { session_id, seq, data }` | **不再做 UTF-8 JSON 转义**，直接投喂前端 `TerminalEngine` |
| `terminal:exit:<id>` | `CoreEvent::TerminalExit { session_id, reason }` | 终端退出通知 |
| `transfer:update` | `CoreEvent::TransferProgress { transfer }` | 文件传输进度 |
| `ai:task:update` | `CoreEvent::AITaskStarted / AITaskUpdated / AITaskCompleted / AITaskFailed` | 对应旧 `created` / `continued` / `paused` / `cancelled` / 步骤推进事件 |
| `settings:update` | `CoreEvent::SettingsUpdated { settings }` | 多窗口同步设置（已脱敏） |
| *（新增）* | `CoreEvent::SessionStatus { session_id, status }` | 会话连接状态变化 |
| *（新增）* | `CoreEvent::Toast { level, message }` | 后台提示 |
