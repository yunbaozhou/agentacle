# Agent Shim 机制 (takeover + agt)

> 最后更新: 2026-06-27

## Shim 工作原理

takeover 会在 `~/.agentacle/bin` 放 `claude.cmd`/`codex.cmd`/`gemini.cmd`（内容 `agt <name> %*`）并前置到 PATH。

## 探测智能体版本号必须绕过 shim

直接 `<exe> --version` 会命中 shim 跑成 `agt <exe>`。

`scan_agents` 的 `probe_version` 调用 `agentacle_takeover::resolve_official(exe)`：
- 遍历 PATH、跳过 shim 目录、按 PATHEXT 找真实二进制
- 找不到则版本为 `None`，**不能 fallback 到裸命令名**
- 用 `status.success()` 守卫，杜绝把 clap 错误文本当版本号渲染

## `agt` 子命令必须覆盖所有被 shim 的智能体

takeover 的 `SHIMMED_AGENTS = ["claude","codex","gemini"]` 三个都装了 `agt <name> %*` shim，所以 `agt` 必须有三个对应子命令，否则 shim 调用会报 "unrecognized subcommand"。

| 子命令 | 行为 |
|--------|------|
| `agt claude` | 走网关启动器 |
| `agt codex` | `launch_passthrough` 透传 |
| `agt gemini` | `launch_passthrough` 透传 |

### 透传细节

- 用 `agentacle_takeover::resolve_official` 找真实二进制
- Windows 下 npm `.cmd` shim 必须走 `cmd /C`，`CreateProcess` 不能直接跑 `.cmd`
- 网关注入 codex/gemini 是未实现的 follow-up

## 单一事实源

`resolve_official` / `same_dir` 是 takeover crate 的单一事实源，cli 与 desktop 共用，**不要在调用方再复制一份**。
