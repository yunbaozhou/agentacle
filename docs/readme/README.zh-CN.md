<div align="center">

<img src="../../apps/desktop/src/assets/agentacle-logos/octopus-v6-coral.svg" alt="Agentacle 图标" width="112" />

# Agentacle

**AI 编程智能体的统一控制中心。**

让 Claude Code、Codex CLI、Gemini CLI 接入任意模型服务商，一键切换模型方案，看清每一个 Token 的去向。所有请求只经过运行在你本机的网关。

[![CI](https://github.com/yunbaozhou/agentacle/actions/workflows/ci.yml/badge.svg)](https://github.com/yunbaozhou/agentacle/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](../../LICENSE)
[![Release](https://img.shields.io/github/v/release/yunbaozhou/agentacle?include_prereleases&sort=semver)](https://github.com/yunbaozhou/agentacle/releases)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](../../CONTRIBUTING.md)

[English](../../README.md) · 简体中文

</div>

---

## 为什么需要 Agentacle

每个编程智能体都有自己的配置文件、自己的「服务商」概念，也都不太愿意告诉你一次会话花了多少。Agentacle 位于智能体和模型服务商之间：

```text
Claude Code / Codex CLI / Gemini CLI / IDE 插件
                    │
                    ▼
        Agentacle 本地网关（仅 127.0.0.1）
     路由 · 协议转换 · 护栏 · 用量统计
                    │
                    ▼
  Anthropic · OpenAI 兼容接口 · OpenRouter · DeepSeek · …
```

你用的仍然是官方智能体。Agentacle 不做新的智能体，不修改智能体的二进制文件，也不会把你的密钥或提示词发往你所选服务商以外的任何地方。

## 功能

| | |
|---|---|
| **服务商连接** | 内置 DeepSeek、百炼、Kimi、MiniMax、OpenRouter、硅基流动、火山方舟、Anthropic 等模板，也支持任意 OpenAI 兼容或 Anthropic 兼容接口。见[服务商模板](../providers.md)。 |
| **模型方案** | 把智能体的角色（Sonnet / Opus / Haiku、推理、工具、回退）映射到真实模型。每个智能体可保存多套方案，一键切换默认方案，或只在当前终端临时使用。 |
| **本地网关** | 仅监听回环地址的反向代理，在 Anthropic Messages、OpenAI Chat Completions、OpenAI Responses 之间做协议转换，支持流式输出。 |
| **命令行无感接入** | `agt claude`、`agt codex`、`agt gemini` 通过网关启动官方 CLI。安装命令行代理后，直接输入 `claude` / `codex` / `gemini` 效果相同。 |
| **用量分析** | 按项目、会话、方案、服务商拆解 Token 和费用，可下钻到单次请求和会话追踪。 |
| **护栏** | 可选的每日 Token 预算（全局或按项目）和失控循环熔断，默认关闭。 |
| **桌面红绿灯** | 桌面挂件显示哪个智能体正在工作、等待授权、已完成或出错，可配提示音。 |
| **会话中心** | 浏览本机对话，续聊空闲对话，或直接向 `agt` 桥接的终端会话发送消息。 |
| **安全优先** | API Key 存入系统钥匙串（带加密回退），每次写配置前自动备份，网关只绑定 `127.0.0.1`。 |
| **迁移** | 从 CC Switch 一键只读导入服务商。界面支持简体中文、English、日本語。 |

## 支持的智能体

| 智能体 | 网关路由 | 状态监控 | 说明 |
|---|---|---|---|
| Claude Code（CLI 与 IDE 插件） | ✅ | ✅ | 主要支持对象 |
| Codex CLI（及 IDE 插件） | ✅ | ✅ | Chat Completions ⇄ Responses 转换 |
| Gemini CLI | ✅ | ✅ | |
| Claude Desktop（本地 Code，Windows） | ✅ | ✅ | 第三方推理配置 |
| WorkBuddy | ✅ | ✅ | 自定义模型同步 |
| DeepSeek Harness | 直连 | ✅ | 服务商同步与无头会话 |
| Cursor | — | 仅检测 | 暂无安全的配置写入目标 |

细节与限制见 [supported-agents.md](../supported-agents.md)。

## 安装

Windows 是主要平台；macOS 和 Linux 安装包由同一条发布流水线产出。

**预构建安装包**随每个 [GitHub Release](https://github.com/yunbaozhou/agentacle/releases) 发布（`<version>` 为版本号，例如 `1.0.0`）：

| 平台 | 文件 |
|---|---|
| Windows x64 | `Agentacle_<version>_x64-setup.exe` |
| macOS Apple Silicon | `Agentacle_<version>_aarch64.dmg` |
| macOS Intel | `Agentacle_<version>_x64.dmg` |
| Linux | `Agentacle_<version>_amd64.AppImage`、`Agentacle_<version>_amd64.deb` |

安装包暂未做代码签名，首次启动时 Windows SmartScreen 和 macOS Gatekeeper 会要求确认。详细步骤见[安装指南](../user-guide/install-guide.md)。

**从源码构建**：见下方[开发](#开发)。

## 快速开始

1. 打开**智能体**，为已安装的工具关联已有连接，或在**服务商连接**中新建连接，选择可共用它的智能体。
2. 打开**模型方案**，为智能体选择连接和模型。首次配置且只有一个可用连接和一个模型时，可以用**快速配置**预填，确认后保存。新 CLI 会话优先使用项目指定的方案，其次使用默认方案。
3. 打开新终端，通过网关启动智能体：

```bash
agt claude            # 或 agt codex / agt gemini
```

智能体照常运行，请求会出现在**诊断**和**用量分析**里。

更完整的步骤见[快速开始](../quick-start.md)。

## 命令行

`agt` 随桌面应用一同安装。

```bash
agt scan                      # 检测已安装的智能体
agt status                    # 查看智能体及各自将使用的方案

agt claude                    # 通过网关启动 Claude Code
agt claude list               # 列出模型方案
agt claude pick <方案>        # 仅在当前终端使用某方案
agt claude set <方案>         # 修改默认方案

agt install-alias             # 让 claude / codex / gemini 命令自动经过 agt
agt uninstall-alias           # 撤销
```

`codex` 和 `gemini` 支持相同的子命令。子命令之后的参数会原样传给官方 CLI。

## 安全与隐私

- 网关只绑定 `127.0.0.1`，拒绝非回环的 `Host` / `Origin`，并要求出示每会话或每安装独立的令牌。
- API Key 存入系统钥匙串（Windows 凭据管理器、macOS 钥匙串、Linux Secret Service），不可用时使用本地加密存储。数据库只保存引用。
- 网关不保存提示词和响应内容。请求日志只保留简短标签，可在设置中关闭。
- 没有账号体系，没有遥测，没有云端组件。
- 不绕过任何服务商的鉴权、付费或用量限制，密钥由你自己提供。

更多内容：[security.md](../security.md) · [project-attribution.md](../project-attribution.md) · 漏洞报告方式见 [SECURITY.md](../../SECURITY.md)。

## 文档

| | |
|---|---|
| [快速开始](../quick-start.md) | 首次使用的完整步骤 |
| [安装指南](../user-guide/install-guide.md) | 安装、卸载、升级、数据位置 |
| [构建指南](../user-guide/build-guide.md) | 自行构建安装包 |
| [服务商模板](../providers.md) | 内置服务商模板一览 |
| [支持的智能体](../supported-agents.md) | 各智能体的支持范围 |
| [架构](../architecture.md) | crate 划分、请求路径、会话中心 |
| [常见问题](../faq.md) | 常见问题排查 |

## 开发

环境要求：Rust（stable）、Node.js 20+、npm，以及所在系统的 [Tauri v2 前置依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
git clone https://github.com/yunbaozhou/agentacle.git
cd agentacle
npm ci --prefix apps/desktop

npm run desktop:dev        # 启动桌面应用（热更新）
cargo test --workspace     # Rust 测试
```

目录结构：

```text
apps/
  cli/            agt：通过网关启动官方智能体 CLI
  desktop/        Tauri v2 + React 桌面应用
crates/
  core/           共享类型
  gateway/        本地网关、协议转换、护栏
  store/          SQLite 持久化
  secret_store/   系统钥匙串与加密回退
  takeover/       PATH 垫片与 shell 别名
  …               详见 docs/architecture.md
docs/             用户与开发文档
```

完整的开发流程见 [CONTRIBUTING.md](../../CONTRIBUTING.md)，约定见 [development.md](../development.md)。

## 社区

- **问题与功能建议**：[GitHub Issues](https://github.com/yunbaozhou/agentacle/issues)
- **提问与讨论**：[GitHub Discussions](https://github.com/yunbaozhou/agentacle/discussions)
- **变更记录**：[CHANGELOG.md](../../CHANGELOG.md)

如果 Agentacle 对你有帮助，欢迎点一个 Star，让更多人看到它。

## 许可证

Agentacle 基于 [MIT 许可证](../../LICENSE)免费开源。

Agentacle 是独立项目，与 Anthropic、OpenAI、Google 及文中提到的其他厂商没有隶属、背书或赞助关系。产品名称和图标是各自所有者的商标，仅用于标识兼容的产品。
