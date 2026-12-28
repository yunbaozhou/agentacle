# 网关 (Gateway) 详细架构

> 最后更新: 2026-06-29

## 核心行为

- 绑定 `127.0.0.1` only，优先端口 8788，失败回退 OS 随机端口
- 启动时带指数退避重试（2s → 4s → 8s，最多 3 次）
- 前端有手动重试按钮（`restart_gateway` command）
- `is_running()` 检查 `GATEWAY_STATUS`（不是 `GATEWAY_PORT`），支持重启后状态更新
- 生产包中网关在 `setup` 钩子里通过 `tauri::async_runtime::spawn` 启动

## 端口说明

- **端口 1420** 仅开发时使用（Vite dev server），生产包用静态文件不走 Vite
- **端口 8788** 是网关首选端口，生产环境中被占用会自动回退

## 技术实现

网关基于 axum 构建，负责反向代理 + 协议翻译。关键代码在 `crates/gateway/`。

## 角色路由 (Role Routing)

`RuntimeResolver::resolve()` 接收 `incoming_model: Option<&str>` 参数，根据请求体中的 `model` 字段路由到对应角色的模型（sonnet/opus/haiku/fable），而非硬编码使用 sonnet。

**路由逻辑** — `crates/gateway/src/lib.rs` 的 `resolve_role()` 函数，匹配顺序：
1. **精确值匹配**（非 primary 角色优先）：incoming model 等于某角色的 model_name → 使用该角色
2. **关键词匹配**（非 primary 角色优先，大小写不敏感）：incoming model 包含角色名（如 `claude-haiku-4-5` 含 `haiku`）→ 使用该角色
3. **回退**：使用 `PRIMARY_ROLE`（sonnet）

这样 Claude Code 通过 `agt claude` wrapper 注入的 `ANTHROPIC_DEFAULT_HAIKU_MODEL` 等环境变量会被正确路由到对应角色，而非全部走 sonnet。

## 相关命令

```powershell
# 查看端口占用
netstat -ano | findstr :1420
netstat -ano | findstr :8788
```

## 模块划分（2026-12 重构后）

| 文件 | 职责 |
|------|------|
| `lib.rs` | 类型与 trait、`Gateway` 构建器、五个入口函数（含 WorkBuddy）、响应助手 |
| `auth.rs` | 入站守卫：Host / Origin / 令牌 |
| `pipeline.rs` | `RequestCtx`：归因 → 解析 → 校验 → 策略 → 转发 → 用量 → 落库；请求追踪（`RequestTrace`）和首包计时也在这里 |
| `attribution.rs` | 会话 / 轮次 / 事项 / 项目归因；读取 Agent 自报的对话 id（`agent_session_id`） |
| `usage.rs` | 上游用量提取、输入拆解与本地缓存估算 |
| `forward.rs` | 各（客户端协议 × 上游协议）的转发与流转换 |
| `hooks.rs` | Claude / Codex hook 与 MSEP ingest 端点 |
| `policy.rs` / `guardrails.rs` | 策略钩子与预算、熔断实现 |
| `session.rs` | 会话控制路由（仅桥接会话挂载） |

宿主用构建器组装：

```rust
Gateway::new(resolver)
    .log_sink(sink)
    .auth_token(token)            // 必须
    .policy(guardrails)           // 可选
    .session_control(bridge)      // 仅 agt 桥接会话
    .record_prompt_text(false)    // 可选：日志不含提示词摘要
    .serve(port)
```

## 入站守卫

顺序：Host 回环 → Origin 回环（若有）→ 令牌。令牌可出现在 `x-api-key`、`Authorization: Bearer`、`x-goog-api-key`、`x-agentacle-token`，或 URL 的 `?token=` / `?key=`（hook 命令和 Gemini 只能放 URL）。

例外：`/workbuddy/v1/chat/completions` 不查网关令牌。WorkBuddy 的 `models.json` 每个供应商只能存一个凭据，这条路由用 `{provider_id}.{proof}` 自己鉴权（`RuntimeResolver::resolve_workbuddy`），并在转发前去掉该凭据。Host 和 Origin 两条照常生效。新增"自带凭据"的路由要在 `auth.rs` 的 `self_authenticated` 里登记，并在 `tests/e2e.rs` 里证明它不接受网关令牌以外的任意请求。

## 一个请求里随日志带出的东西

- `RouteIdentity`（`RuntimeTarget.identity`）：解析出目标时的运行时 / 供应商快照。日志用它，而不是事后再查"当前默认运行时"。
- `RequestTrace`（挂在 `TokenUsage.trace`）：请求的模型、实际首选模型、回退状态码、首包和完成耗时、用量来源说明。流式请求先写 `pending`，流结束时由 `finish_stream` 补全。
- `agent_session_id`：Agent 自报的对话 id（Claude Code 的 `x-claude-code-session-id`、Codex 的 `thread-id`）。`agt` 用它把终端和会话中心里的对话对上，见 `session-center.md`。

## 新增入口的做法

1. 在 `lib.rs` 声明一个 `Endpoint` 常量（agent、日志路径、流式错误是否要用 SSE）。
2. 在 `Dispatch` 加一个分支，指向 `forward.rs` 里的转发函数。
3. 入口函数只做：`RequestCtx::begin` → `admit` → `forward`。自己解析运行时的入口（WorkBuddy）用 `admit_target`。
4. 在 `tests/e2e.rs` 加对应用例。
