# 会话中心与终端直连

> 最后更新: 2026-12-18

## 两条发送通道

会话中心是独立窗口（`session_chat.rs` + `components/dashboard/session-chat.tsx`，URL `index.html?window=session-chat`）。它从本机 transcript 读出对话，往一个对话里发消息有两条路：

| 通道 | 适用 | 做法 |
|------|------|------|
| 原生续聊（`chat_send`） | 对话已空闲（完成 / 取消 / 失败） | 另起一个 CLI 进程：`claude -p --resume <id>` / `codex exec resume <id>`；Codex 被占用时走 app-server 队列 |
| 终端直连（`chat_live_*`） | 对话正在 `agt` 桥接的终端里运行，**包括执行中和等待授权** | 不起新进程，把消息 / 按键直接打进那个终端 |

对话带 `live` 时前端只走直连：发送框始终可用，`busy` / `codexLocked` 不再拦截。回复落在原终端和原 transcript 里，历史靠 hook 推送和 5s 轮询刷新。等待授权（amber）时终端画面自动展开，快捷键 `⏎ Esc ↑ ↓ Tab ⇧Tab 1 2 3 y n Ctrl+C` 用来批准、选择、中断。

## 原生续聊走哪条路

对话如果曾经过 Agentacle 的网关（`gateway_conversations` 表里有记录，由 `agt` 和桌面网关的日志在看到 Agent 自报的对话 id 时写入），续聊就经 `agt <agent> …` 启动，和它原来的运行方式一致：同一个运行时、同一个供应商。否则直接起官方 CLI。

不这样做的后果：用第三方供应商跑的对话被官方 CLI 续上，会换成 Agent 自己的登录（另一个供应商、账号和账单），没登录就直接失败。没有记录的对话（升级前的、一直走官方登录的）行为不变。

`agt` 的位置按"安装包资源目录 → 可执行文件同目录 → shim 目录"查找（`session_chat.rs::agt_exe`）。停止时在 unix 上杀整个进程组，Windows 上 `taskkill /T`：`agt` 是启动器，只杀它会留下 Agent。

## 数据流

```
用户终端 ──按键──▶ agt ──▶ PTY ──▶ Agent TUI
    ▲               │ ▲
    └────输出───────┘ └── 会话中心（文本 / 按键）
                    └──▶ 内存中的屏幕（vt100）──▶ 会话中心
```

- `agt` 启动 Agent 时若开启了桥接，就把它放进自己持有的伪终端（`crates/session_bridge`），用户终端进入 raw 模式做原样转发。
- 每个 `agt` 会话的回环网关在桥接开启时多挂两条路由：
  - `POST /_agentacle/session/input`：发送文本 / 按键
  - `GET  /_agentacle/session/screen`：读取当前屏幕（纯文本）
- `agt` 在 `{data_dir}/Agentacle/sessions/<终端 id>.json` 写入描述文件（端口 + 令牌，unix 下 0600），退出时删除。
- 桌面端 `session_chat/live.rs` 读描述文件、代发请求。**令牌和端口不进 WebView**，前端只用和其他命令相同的 `Target { agentId, projectId, sessionId }` 指代会话。

## 终端和对话怎么对上

发错对话无法撤回，所以**只认 Agent 自己报的对话 id，不按"同目录"猜**。

1. Agent 的每个模型请求都带着自己的对话 id（就是 transcript 的文件名）：
   - Claude Code：`x-claude-code-session-id` 头，或 `metadata.user_id` 里的 `session_id`（旧版是 `…_session_<id>` 后缀）
   - Codex：`thread-id` / `session-id` 头，或 `prompt_cache_key`
   网关读出它（`attribution.rs::agent_session_id`），放进 `RequestOutcome.agent_session_id`。
2. `agt` 的请求日志把它交给 `SessionBinder`（`apps/cli/src/launch.rs`），写进描述文件的 `agentSessionIds`（按时间先后，最多 8 个）。`claude --resume <id>` / `codex resume <id>` 启动时从命令行预先写入。
3. 桌面端取**最近一个有 transcript 的 id** 作为这个终端当前的对话（`live.rs::conversation`）。必须这样取：Codex 会为旁支工作另开线程并上报它的 id，这种 id 没有 transcript，只记"最后一个"会绑错。

还没对上的终端（没发过消息、官方直连模式、Gemini 这类读不到历史的 Agent）以**终端会话**行出现在列表里：没有历史，只有终端画面和输入框。一旦对上，这一行变成对应的对话，窗口靠 `terminalId` 自动跟过去。

### 在终端里换了对话

`/clear`、`/new` 之后到发出第一条消息之前，Agent 还没报新对话的 id。开了「项目事件关联」（hook）时，Agent 会为旧对话发 `SessionEnd`，桌面端据此立刻解除旧对话和这个终端的关联（`live.rs::left`）：旧对话不再显示直连，终端以"终端会话"行出现，直到新对话被报上来。之后在同一个终端里回到旧对话（任何后续 hook 事件）或用 `--resume` 新开终端，关联恢复。

没开 hook 时没有这个信号：这段时间里从会话中心发往旧对话的消息会进入新对话（它仍然出现在那个终端里，随后列表会跟到新对话）。

## 输入的形态（`SessionInput`，按字段顺序应用）

| 字段 | 用途 | 送达方式 |
|------|------|---------|
| `text` | 一条消息 | Agent 开了 bracketed paste 时整体粘贴（换行保留）；否则换行转空格 |
| `keystrokes` | 菜单选择（`1` `y` `n`） | 逐字符按键，**不能**走粘贴——菜单响应的是按键不是粘贴 |
| `keys` | Enter / Esc / 方向键 / Tab / Ctrl+C | 对应的终端字节序列 |
| `submit` | 文本后回车 | 粘贴后等 150ms 再发 `\r`，否则 TUI 会把回车当成粘贴的一部分 |

文本里的控制字符一律丢弃，消息无法夹带转义序列。直连只能发文字：文本附件并入消息，图片返回 `liveImages`。

## 何时桥接

同时满足才桥接，否则走原来的直接启动：

1. 设置里开启了「终端直连」（`preferences.json` 的 `sessionBridge`，或环境变量 `AGT_SESSION_BRIDGE=1`）
2. `agt` 的 stdin 和 stdout 都是终端（管道、IDE 集成、脚本不桥接）
3. 参数是交互式启动（`-p/--print/--version/--help`、`mcp`、`exec` 等一次性命令不桥接）

PTY 起不来时（`SessionBridge::started()` 为 false）自动回退为直接启动。官方直连模式也能桥接：此时网关只提供会话路由，不代理任何请求，所以也读不到对话 id（只有 `--resume` 能预先对上）。

## 注意事项

- raw 模式下 Ctrl+C 是发给 Agent 的按键，不是给 `agt` 的信号；`agt` 只处理终止请求（SIGTERM/SIGHUP、Windows 关窗），杀掉 Agent 后恢复终端。
- 终端尺寸靠 250ms 轮询同步（Windows 没有 resize 信号）。
- Windows 路径（ConPTY + `ENABLE_VIRTUAL_TERMINAL_INPUT`）在 `session_bridge/src/host.rs`。**这部分未在 Windows 上实跑过**，默认关闭即出于此。
- `.cmd`/`.bat` 垫片在桥接模式下一律经 `cmd /C` 启动（PTY 层没有批处理支持）。
- 屏幕只保存在内存里，不落盘。
- `agt claude` 只把会话令牌作为 `ANTHROPIC_AUTH_TOKEN` 传给 Claude Code，并移除 `ANTHROPIC_API_KEY`：令牌每次启动都不同，作为 API Key 传入会让 Claude Code 每次都弹"是否使用这个 API Key"。
- 新增往会话里写入的命令时，权限加在 `permissions/agentacle.toml` 的 `session-chat`（只对 `session_chat` 窗口开放），不要加进 `default.json`。
