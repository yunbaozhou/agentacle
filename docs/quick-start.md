# 快速开始

本指南帮助你在 5 分钟内完成 Agentacle 的安装和首次使用。

## 前提条件

- 已安装 [Claude Code](https://docs.anthropic.com/en/docs/claude-code)
- 拥有一个 OpenAI Compatible Provider 的 API Key（如 DeepSeek、百炼等）

## 1. 下载安装

### Windows

1. 从 [Releases 页面](https://github.com/yunbaozhou/agentacle/releases/latest) 下载 `Agentacle_1.0.0_x64-setup.exe`
2. 双击运行安装程序
3. 安装完成后，Agentacle 会自动启动

> **提示：** Windows SmartScreen 可能弹出警告，点击「仍要运行」即可。

### macOS

1. 下载对应架构的 DMG 文件：
   - Apple Silicon (M1/M2/M3): `Agentacle_1.0.0_aarch64.dmg`
   - Intel: `Agentacle_1.0.0_x64.dmg`
2. 双击 DMG，将 Agentacle 拖入 Applications
3. 首次打开：「系统设置 → 隐私与安全性 → 仍要打开」

### Linux

```bash
# AppImage
chmod +x Agentacle_1.0.0_amd64.AppImage
./Agentacle_1.0.0_amd64.AppImage

# Debian/Ubuntu
sudo dpkg -i Agentacle_1.0.0_amd64.deb
agentacle
```

## 2. 验证安装

打开**新的终端窗口**，运行：

```bash
agt --version
```

应输出版本号，例如 `agt 1.0.0`。

> 如果提示 `agt: command not found`，请关闭所有终端重新打开，或手动将 `~/.agentacle/bin` 添加到 PATH。

## 3. 启动 Agentacle

- **Windows：** 开始菜单搜索「Agentacle」
- **macOS：** Launchpad 或 Applications 文件夹
- **Linux：** 应用菜单或命令行 `agentacle`

启动后你会看到 Agentacle 主界面，左侧导航栏包含 Provider、Runtime、日志等模块。

## 4. 添加 Provider

以百炼（阿里云）为例：

1. 点击左侧「Provider」菜单
2. 从模板列表中选择「百炼」
3. 点击「添加」
4. 填写配置：
   - **名称：** 我的百炼账号（自定义）
   - **API Key：** 粘贴你的百炼 API Key
5. 点击「保存」

## 5. 获取模型列表

1. 在 Provider 详情页，点击「获取模型」按钮
2. Agentacle 会自动调用 `/models` API
3. 模型列表将显示在下方，如：
   - `deepseek-r1`
   - `deepseek-v3`
   - `qwen-max`
   - `qwen-plus`

## 6. 创建 Runtime

1. 点击左侧「Runtime」菜单
2. 点击「新建 Runtime」
3. 填写配置：
   - **名称：** 默认开发
   - **Provider：** 选择刚才创建的「我的百炼账号」
   - **主模型：** deepseek-r1
   - **Sonnet 映射：** deepseek-r1
   - **Opus 映射：** deepseek-r1
   - **Haiku 映射：** deepseek-r1
4. 点击「保存」

## 7. 启动 Claude Code

打开**新的终端窗口**，运行：

```bash
claude
```

此时 Claude Code 会启动，但所有 API 请求都通过 Agentacle 网关透明转发到你配置的百炼账号。

你可以在 Claude Code 中正常使用，界面无任何变化。

## 8. 切换 Runtime

在 Agentacle 的 Runtime 页面：

1. 点击某个 Runtime 的「设为默认」按钮
2. 新启动的 Claude Code 将自动使用新 Runtime

或通过 CLI 指定：

```bash
agt claude pick 深度推理   # 仅当前终端生效
agt claude set 深度推理    # 设为默认
```

## 工作原理

```text
终端输入 claude
  → ~/.agentacle/bin/claude.cmd (shim)
    → agt claude
      → 设置环境变量 (ANTHROPIC_BASE_URL, API_KEY 等)
      → 启动官方 claude CLI
        → Claude 请求 → Agentacle 网关 (127.0.0.1:8788)
          → 网关解析 Runtime → 查找 Provider
          → 协议转换 (Anthropic → OpenAI)
          → 转发到百炼 API
          → 响应转换 → 返回给 Claude
```

全程不修改 Claude 的配置文件，不安装证书，不修改系统环境变量。

## 下一步

- 创建更多 Runtime（快速编码、深度推理、代码评审）
- 添加更多 Provider（DeepSeek、OpenRouter 等）
- 查看 [FAQ](faq.md) 解决常见问题
- 查看 [架构文档](architecture.md) 了解技术细节
