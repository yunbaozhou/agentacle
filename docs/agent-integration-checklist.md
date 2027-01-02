# 新 Agent 接入清单与 DeepSeek Harness 复盘

接入前，先列出这个 Agent 支持的入口和数据来源。验收时，用同一条两轮会话走完从创建、执行、查看跟踪到重启后续聊的流程。每项记录“已验证、未验证、不支持”之一，附测试名或复现步骤。不支持的能力要说明原因、界面表现和替代入口。

## 这次为什么能聊天却没有跟踪

DeepSeek Harness 的会话中心直接运行 `dsh headless`，请求不经过 Agentacle 网关。它能生成本地历史，但网关没有对应的请求日志。会话中心能读出对话时，跟踪还存在三处缺口。

| 现象 | 原因与修复位置 | 验收方法 |
| --- | --- | --- |
| 日志页找不到会话，消息内点击“跟踪”也不可用 | `apps/desktop/src-tauri/src/workbench.rs` 的 `session_trace` 对列表和单条查询共用同一筛选条件，原先排除了 `deepseek-harness` | 从日志列表和消息按钮分别打开同一会话，核对会话 ID 和选中轮次 |
| 会话可见，时间线仍为空 | `crates/core/src/session_trace.rs` 的 `read` 拒绝该 ID，原解析器只读取 `timestamp`，Harness v4 使用毫秒字段 `time` 和独立事件 | 用下表的事件生成临时记录，验证模型、工具、耗时、用量和结束状态 |
| 智能体筛选项或详情标题缺失 | `apps/desktop/src/components/logs/session-trace.tsx` 单独维护名称映射 | 在筛选器选择 DeepSeek Harness，搜索名称并检查详情标题 |

### Harness v4 跟踪字段

| 事件 | 解析与防错 |
| --- | --- |
| `turn/start`、`user/message` | 每轮只建一次。仅对 `data.source.kind = user` 的可见内容生成脱敏预览，忽略内部提醒、附件正文和系统消息。 |
| `request/context`、`step/start`、`assistant/message` | 读取模型和上下文窗口。一个步骤还可能执行工具，模型耗时从步骤开始算到回复落盘。进行中或缺失时间时保留未知值。 |
| `assistant/message.data.usage` | 输入合计为 `inputTokens + cacheReadTokens + cacheWriteTokens`。输出使用 `outputTokens`。不要再叠加 `totalTokens`、推理 token 或流中的重复用量。缺失的用量显示未知。 |
| `tool/call`、`tool/result` | 用 `data.callId` 配对 `data.message.toolCallId`，通过 `data.message.isError` 识别失败。回复中的 `tool-call` 块会重复出现，不能再建一次工具步骤。仅输出安全名称、动作类别、时间和状态。 |
| `assistant/attempt`、`turn/end` | 未形成回复的尝试也可能是取消。只根据明确的错误标记判断模型失败。核对完成、取消、截断、失败以及中途关闭时的表现。 |

## 接入过程中容易遗漏的环节

以下是本次实现和测试中需要保留的兼容处理及能力边界。其他 Agent 需要按自己的协议逐项核对。

| 环节 | Harness 的具体情况 | 下一个 Agent 要检查什么 |
| --- | --- | --- |
| 身份与探测 | `deepseek-harness` 与 `deepseek` 是两个 ID。`dsh` 可能指向同名程序，要识别预发布版本并排除无关输出。Web 配置存在也不代表 CLI 能启动。 | 核对 `agent_registry`、桌面端可执行文件解析、名称、图标、安装提示和平台路径。分别测试仅配置、仅 CLI、缺失、同名程序和自定义目录。 |
| 模板和升级 | 新增服务商模板还需注册内置 Agent 和模板版本。数据库可能只预留了自定义请求头引用，并没有实际请求头。 | 同时验证全新安装和已有数据库升级，检查模板去重、模型协议、空引用、禁用与删除，避免只在新环境可用。 |
| 模型选择 | 项目方案、默认方案、手动模型和旧会话绑定共存。同一服务商可能有多个模型。 | 在智能体、服务商连接、模型方案和会话窗口分别验证。新建时检查优先级，续聊时检查已保存选择。模型被禁用、删除或换服务商后不得静默发给另一模型。 |
| 两种配置 | 会话中心按轮使用临时 `DSH_HOME`，由子进程环境传递密钥。Web 使用独立的 `profiles/web/cordis.patch.yml`，需手动应用、重启并选模型。两边历史也独立。 | 区分直连、网关、Web 配置和终端桥接。写明每种入口的配置、历史、跟踪、用量来源，以及切换和删除后哪些副本仍保留。 |
| 写入与恢复 | 手动应用到 Web 会将密钥写入第三方 `.credentials.yaml`，备份也可能包含明文。配置和凭据要成对恢复。 | 通过 `AgentAdapter` 和现有备份机制操作。检查未知格式、文件锁、链接、并发修改、引用冲突、备份失败和第二个文件写入失败。保留用户自定义字段。敏感值走 `secret_store`，禁止把凭据和原始会话提交到仓库。 |
| 会话发现 | 主会话在 `~/.agentacle/harness/sessions`，使用 `session-<UUID>`。目录名需匹配会话头，且 `delegationDepth` 为 0。项目根和原始工作目录可能不同。 | 核对 `session_activity.rs` 的发现规则、`session_chat.rs` 的路径校验、续聊参数和 `session_chat/route.rs` 的选择持久化。覆盖项目子目录、临时会话、子代理排除、路径越界及重复 ID。 |
| 会话列表标题 | 所有 Agent 默认使用首条已发送的可见用户消息，保留会话中心手动命名。新格式在 `session_chat::message` 中解析为脱敏的 `Role::User`，历史和标题共用解析器，无需单独注册标题。 | 用临时会话验证首轮发送、续聊和重新加载后标题一致，排除内部上下文、附件正文和敏感值。仅在没有可用首条消息时回退到原生标题或项目名。 |
| 流式交互 | 启动后从 CLI 事件绑定正式 ID，续聊核对 ID。headless 不支持实时交互审批。 | 测试首轮、继续、停止、空回复、异常退出和重启恢复。按能力验证附件、提问、审批和排队。不可用时隐藏入口或说明限制。 |
| 监控与跳转 | 草稿 ID 被正式 ID 替换时应保留同一盏灯，避免重复条目。没有历史文件时也可能已经失败。 | 核对监控名单、状态映射、悬浮窗名称和点击目标。验证同一项目并行两条会话、失败重试、完成后定位原会话。 |
| 跟踪与统计 | 直连可以有本地跟踪，同时没有网关请求、价格或 HTTP 指标。 | 对每条发送路径单独验证本地跟踪和网关日志。区分无记录、部分记录、读取失败和有记录但字段缺失。禁止用估值补齐未报告数据。 |

## 提交前逐项验收

- [ ] 在临时目录构造脱敏记录，包含至少两轮、一次工具调用、一次失败或取消。验证预览、时间、用量、脱敏、损坏行以及缺失字段。禁止用真实用户配置或复制真实对话做测试。
- [ ] 用模拟服务验证新建、续聊、停止和重新打开。确认项目、工作目录、会话 ID、模型选择与标题一致，监控灯能跳回原会话。
- [ ] 从消息内“跟踪”和日志页会话列表分别打开同一记录。切换不同轮次，核对时间线、工具去重、用量和问题标签。关闭网关日志来源后再测一次本地跟踪。
- [ ] 核对中、英、日文案及加载、空白、报错、未安装和未配置状态。检查截图、日志和错误中没有密钥、隐藏推理、工具参数或原始输出。
- [ ] 按下列命令执行回归，记录跳过原因；更新 [支持范围](supported-agents.md)，提交前检查暂存差异和未跟踪文件。

### 可复用的验证命令

在仓库根目录执行。新 Agent 应添加自己的临时样本与测试，替换下面的 Harness 专项过滤条件。

```sh
cargo test --locked -p agentacle-core session_trace::tests
cargo test --locked --workspace harness
node --test apps/desktop/scripts/session-runner.test.mjs
npm --prefix apps/desktop run build
cargo test --workspace --locked --no-fail-fast
git diff --cached --check
```

本机安装了 Harness 且 `dsh` 在 PATH 中时，单独运行下列默认跳过的集成测试。它在临时目录启动真实 CLI，使用本地模拟服务执行两轮，校验续聊、历史和跟踪，无需生产密钥。

```sh
cargo test --locked -p agentacle-desktop --lib harness_sends_and_resumes_against_loopback -- --ignored
```
