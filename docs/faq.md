# 常见问题

## 一般问题

### Agentacle 是什么？

Agentacle 是 AI 编程助手的运行时管理器。它不替代 Claude Code 等官方 Agent，而是作为中间层统一管理你的 Provider 账号、API Key、模型配置和 Runtime，通过本地网关实现透明代理。

### Agentacle 会上传我的数据吗？

不会。Agentacle 是纯本地应用：
- API Key 存储在你的系统密钥环中
- 配置数据存储在本地 SQLite 数据库
- 网关仅监听 `127.0.0.1`，不对外暴露
- 没有任何遥测或数据上传功能

### 支持哪些 AI Agent？

Claude Code、Codex CLI、Gemini CLI 可以通过网关路由和监控；另外支持 Claude Desktop（本地 Code）、WorkBuddy 和 DeepSeek Harness 的部分集成，Cursor 目前仅能检测。完整说明见[支持的智能体](supported-agents.md)。

### 和直接修改 claude config 有什么区别？

| 方式 | 优点 | 缺点 |
|------|------|------|
| `claude config` | 简单直接 | 只能配一个 Provider，切换麻烦，无备份 |
| Agentacle | 多 Provider、多 Runtime、自动备份、一键切换 | 需要安装额外软件 |

Agentacle 的优势在管理多个 Provider 账号和频繁切换场景时尤为明显。

---

## 安装问题

### Windows: SmartScreen 弹出「Windows 已保护你的电脑」

这是正常现象。Agentacle 的安装包暂未做代码签名，点击：

1. 「更多信息」
2. 「仍要运行」

### macOS: 提示「无法验证开发者」或「已损坏」

1. 打开「系统设置 → 隐私与安全性」
2. 在「安全性」区域找到 Agentacle，点击「仍要打开」

如果上述方法不生效，在终端执行：

```bash
sudo spctl --master-disable
sudo xattr -rd com.apple.quarantine /Applications/Agentacle.app
sudo spctl --master-enable
```

### Linux: AppImage 无法运行

```bash
chmod +x Agentacle_1.0.0_amd64.AppImage
./Agentacle_1.0.0_amd64.AppImage
```

如果报缺少依赖：

```bash
# Debian/Ubuntu
sudo apt install libwebkit2gtk-4.1-0 libappindicator3-1
```

### 运行 `agt --version` 提示找不到命令

Agentacle 安装时会添加 `~/.agentacle/bin` 到 PATH。请：

1. 关闭所有终端窗口
2. 重新打开新终端
3. 再试一次

如果仍然不行，手动添加 PATH：

```bash
# Linux/macOS - 添加到 ~/.bashrc 或 ~/.zshrc
export PATH="$HOME/.agentacle/bin:$PATH"

# Windows - 在系统环境变量中添加
# C:\Users\<用户名>\.agentacle\bin
```

---

## 使用问题

### 运行 claude 后直接报 401 错误

这说明 `claude` 命令没有经过 Agentacle 网关，直接请求了 Anthropic 官方 API。

**排查步骤：**

1. 确认 `agt --version` 能正常运行
2. 检查 PATH 优先级：
   ```bash
   # 应该看到 ~/.agentacle/bin/claude.cmd 排在最前面
   where claude    # Windows
   which -a claude # Linux/macOS
   ```
3. 如果官方 `claude.exe` 排在前面，需要调整 PATH 顺序
4. 关闭终端重新打开再试

### API Key 保存失败

可能原因：
- 系统密钥环不可用（Linux 无桌面环境）
- 权限不足

**解决方案：**
Agentacle 会自动降级到加密 SQLite 存储。如果仍然失败，检查 `~/.agentacle/` 目录权限。

### 网关启动失败（端口被占用）

Agentacle 网关默认监听 `127.0.0.1:8788`。如果该端口被占用：

1. 找到占用端口的进程：
   ```bash
   # Windows
   netstat -ano | findstr 8788
   # Linux/macOS
   lsof -i :8788
   ```
2. 终止该进程，或重启 Agentacle（会自动选择可用端口）

### 如何查看当前使用哪个 Runtime？

- **GUI：** 打开 Agentacle → Runtime 页面，带「默认」标签的是当前 Runtime
- **CLI：** `agt status` 查看各智能体将使用的 Runtime，`agt claude list` 列出全部 Runtime

### 如何恢复原始 Claude 配置？

Agentacle 在每次修改配置前都会自动备份。恢复方法：

1. 打开 Agentacle
2. 进入「账号」页面
3. 找到对应的 Claude Code 账号
4. 点击「禁用」按钮

这会恢复 Claude Code 的原始配置文件。

### 如何完全卸载 Agentacle？

**Windows：** 通过「设置 → 应用」正常卸载，会自动清理 PATH 和 shim 文件。

**macOS：** 删除 `/Applications/Agentacle.app`，然后：
```bash
rm -rf ~/.agentacle
```

**Linux：**
```bash
# AppImage - 直接删除文件
# deb - sudo dpkg -r agentacle
rm -rf ~/.agentacle
```

卸载后 `claude` 命令会恢复为直接调用官方 CLI。

---

## 技术问题

### Agentacle 的工作原理是什么？

```text
Claude Code → 本地网关 (127.0.0.1) → Provider API
```

1. Agentacle 启动时在 `127.0.0.1` 上运行本地网关
2. 安装 shim 使 `claude` 命令经过 Agentacle
3. Agentacle 设置环境变量 `ANTHROPIC_BASE_URL=http://127.0.0.1:8788`
4. Claude 的请求到达本地网关
5. 网关根据当前 Runtime 解析 Provider 配置
6. 如果 Provider 是 OpenAI Compatible，自动转换协议（Anthropic → OpenAI）
7. 转发请求到真实 Provider API，返回响应给 Claude

### 网关会影响性能吗？

本地网关在同一台机器上运行，增加的延迟通常 < 1ms，对实际使用无感知影响。流式输出（SSE）也完整支持。

### 如何查看请求日志？

打开 Agentacle → 「日志」页面，可以看到每次请求的：
- Agent 类型
- Provider 名称
- 使用的模型
- 响应状态码
- 请求耗时

### 数据存储在哪里？

| 数据 | 存储位置 |
|------|----------|
| 配置数据库 | `~/.agentacle/agentacle_v2.sqlite3` |
| API Key | 系统密钥环（或加密 SQLite） |
| 配置备份 | `~/.agentacle/backups/` |
| 请求日志 | SQLite 数据库（最近 1000 条） |

---

## 已知限制

### 当前版本

- 无代码签名（安装时可能有安全警告）
- 无自动更新（需手动下载新版本）
- 无云同步（配置仅存储在本地）
- 无团队协作功能

### 技术限制

- macOS 版本未公证（首次打开需手动允许）
- 不支持 Claude Code 的 OAuth 登录模式
- 网关不支持 WebSocket（仅 HTTP/SSE）

这些限制将在后续版本中逐步解决。

## 获取帮助

- 提交 Issue: [github.com/yunbaozhou/agentacle/issues](https://github.com/yunbaozhou/agentacle/issues)
- 架构文档: [docs/architecture.md](architecture.md)
- 安全文档: [docs/security.md](security.md)
