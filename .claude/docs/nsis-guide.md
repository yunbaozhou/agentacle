# NSIS 安装/卸载钩子细节

> 最后更新: 2026-06-27

## PATH 操作必须容错

`HKCU\Environment\Path` 的 token 比较必须用 `StrCmp`（大小写不敏感）而非 `!=`（大小写敏感），且需先去掉尾部 `\` 再比较。

Windows 路径大小写不一致是常态（`C:\Users\Alice` vs `C:\Users\ALICE`），精确匹配会导致卸载时 PATH 条目残留，使 `claude`/`codex` 命令仍走 shim 而报错。

## 卸载分两阶段钩子

### PREUNINSTALL（Tauri 主卸载前）

`NSIS_HOOK_PREUNINSTALL` 负责：
- 删 shim（`~/.agentacle/bin/` 下的 `.cmd` 文件）
- 清理 PATH
- 清理 `~/.agentacle/`

### POSTUNINSTALL（Tauri 主卸载后）

`NSIS_HOOK_POSTUNINSTALL` 负责：
- 条件删除 `%APPDATA%\Agentacle\`（数据库、密钥）
- 条件删除 Tauri WebView 缓存

### 两阶段通信

两阶段通过 `$R0` 共享用户选择（1=全删, 0=保留数据）。

## 目录区分

| 目录 | 内容 | 生命周期 |
|------|------|----------|
| `%APPDATA%\Agentacle\` | 数据库、密钥 | 用户数据 |
| `%USERPROFILE%\.agentacle\` | shim、备份 | 安装产物 |

两者是不同的目录，不要混淆。

## 相关代码

- `apps/desktop/src-tauri/nsis/hooks.nsh`
