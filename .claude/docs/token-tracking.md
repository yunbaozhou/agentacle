# Token 用量追踪（两阶段日志）

> 最后更新: 2026-06-27

## 问题

流式响应 token 数据在最后一个 SSE chunk 才出现，但 `log_outcome` 在流开始前就调用了。

## 解决方案

| 场景 | 策略 |
|------|------|
| 非流式 | 一次性写入全部数据 |
| 流式 | 先 INSERT 基础信息（`record_with_id` → 返回 log_id），流结束后 UPDATE token 字段 |

### 流式流程

1. `record_with_id` INSERT 基础信息，返回 log_id
2. 流结束后通过 `oneshot::Receiver<TokenUsage>` 信号触发 `update_tokens`
3. `tokio::spawn` 后台任务执行 UPDATE

## Anthropic 流式路径

用 `AnthropicSseObserver`（`std::sync::Mutex`，因为 `.map()` 闭包是同步的）从 `message_start`/`message_delta` 事件提取 usage 但**不修改字节流**。

cache 字段是 Anthropic 独有的，OpenAI 兼容供应商永远为 NULL。

## OpenAI 流式路径

在 `StreamConverter` 中捕获最终 chunk 的 `usage`（需要先注入 `stream_options.include_usage = true`）。

## API 签名

`record_request_log()` 返回 `Result<String>`（log id），用于两阶段日志的 phase 2 UPDATE。调用方如不需要 id 可用 `let _ =` 忽略。
