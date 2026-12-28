# 改名兼容：RuntimeDeck → Agentacle，`rtd` → `agt`

产品先后叫过 AgentHub、RuntimeDeck，现在叫 Agentacle；命令行从 `rtd` 改为 `agt`。
代码、crate、目录、安装包全部使用新名字。旧名字只允许出现在下面列出的兼容代码里，
新增代码不要再写旧名字。

## 数据迁移（只复制，不删除旧数据）

入口：`crates/core/src/legacy.rs` 的 `migrate()`，桌面端（`run()` 最开头）和 `agt`
（`open_store()`）都调用它，规则只有这一份。

| 旧位置 | 新位置 | 说明 |
|---|---|---|
| `{data_dir}/RuntimeDeck/` | `{data_dir}/Agentacle/` | 整个目录，`logs/` 除外 |
| `runtimedeck_v2.sqlite3`（含 `-wal` / `-shm`） | `agentacle_v2.sqlite3` | 复制时改名 |
| `{data_local_dir}/RuntimeDeck/` | `{data_local_dir}/Agentacle/` | Windows 上的非漫游数据目录 |
| `~/.runtimedeck/` | `~/.agentacle/` | `bin/` 除外（旧垫片和旧 CLI） |

- 新目录里的 `.migrated_from_runtimedeck` 是完成标记，迁移只跑一次。
- 新位置已有的文件不覆盖；唯一例外是比旧库小的数据库（迁移前被建出来的空库）。
- `gateway.token` 一并复制，所以旧版写进 Agent 配置的令牌继续有效。
- 更早的 AgentHub 数据走同一条路径（没有 RuntimeDeck 数据时才用）。
- WebView 存储目录按应用标识命名（`dev.runtimedeck.desktop` → `dev.agentacle.desktop`），
  `migrate_legacy_webview_profile()` 在第一个窗口打开前整目录复制；
  `public/theme-init.js` 再把 `runtimedeck-*`、`rtd.*` 的 localStorage 键复制成新键名。

## 仍然接受的旧输入

| 位置 | 旧名字 | 处理 |
|---|---|---|
| 网关钩子路径 | `/_runtimedeck/claude-hook`、`/_runtimedeck/codex-hook` | 路由保留；下次同步钩子时改写成新路径 |
| 网关请求头 | `x-runtimedeck-token`、`x-runtimedeck-project-*`、`x-runtimedeck-session-id` | 与新名字等价 |
| 请求体 | `metadata.runtimedeck` | 与 `metadata.agentacle` 等价 |
| 系统钥匙串服务名 | `RuntimeDeck` | 读不到新条目时回退读取，并写回新服务名 |
| `preferences.json` 启动模式 | `runtime-deck` | serde alias |
| Shell 配置里的别名块 | `# >>> runtimedeck alias >>>` | 重写为新块 |
| 垫片目录 | `~/.runtimedeck/bin`、`~/.agenthub/bin` | 查找官方 Agent 时跳过；Windows 上从 PATH 移除并删掉垫片脚本 |

## `rtd` 别名

- Windows：安装器和 `agentacle_takeover::ensure()` 都会在 `~/.agentacle/bin` 写 `rtd.cmd` / `rtd.ps1`，转给 `agt`。
- macOS / Linux：接管开启时写入的别名块里带 `alias rtd="agt"`。
- 桌面端启动时调用 `adopt_legacy_takeover()`，把旧命令下的接管迁到新命令。
  macOS / Linux 上只有在找得到 `agt` 时才改写别名块，否则保留旧块（旧二进制还在，`claude` 不会失效）。

## 故意保留旧名字的标识符

| 标识符 | 位置 | 原因 |
|---|---|---|
| `runtimedeck`、`runtimedeck_gateway` | Codex 的 `config.toml` provider id | Codex 把 provider id 存进每条对话，改名后旧对话无法续聊，已开启的集成也无法干净关闭 |
| `runtimedeck-gateway` | `LEGACY_GATEWAY_KEY` | 这是早期写进 Agent 配置的共享占位符原文，用来识别并升级旧配置 |
| `# >>> runtimedeck powershell alias >>>` | `crates/takeover` | 早期版本写进 PowerShell profile 的块，只用于清理 |

## 没有自动处理的情况

- Windows 上旧的 RuntimeDeck 应用本身不会被新安装器卸载，需要用户手动卸载。
- macOS / Linux 上用户手动复制到 `/usr/local/bin/rtd` 的旧二进制不会被替换。
- 仓库地址已统一为 `github.com/yunbaozhou/agentacle`；旧地址 `github.com/runtimedeck/runtimedeck` 不再出现在文档和 `Cargo.toml` 里。
- `.claude/settings.local.json`（本机权限白名单）和 `.claude/plans/`（历史方案）保持原样。
- Windows 专用代码（注册表 PATH、垫片）和 NSIS 脚本在 Linux 上无法编译验证，以 CI 的 Windows 任务为准。
