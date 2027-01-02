<div align="center">

<img src="apps/desktop/src/assets/agentacle-logos/octopus-v6-coral.svg" alt="Agentacle logo" width="112" />

# Agentacle

**One control center for your AI coding agents.**

Run Claude Code, Codex CLI and Gemini CLI on any model provider, switch launch plans in one click, and see where every token goes — all through a gateway that never leaves your machine.

[![CI](https://github.com/yunbaozhou/agentacle/actions/workflows/ci.yml/badge.svg)](https://github.com/yunbaozhou/agentacle/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/yunbaozhou/agentacle?include_prereleases&sort=semver)](https://github.com/yunbaozhou/agentacle/releases)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

English · [简体中文](docs/readme/README.zh-CN.md)

</div>

---

## Why Agentacle

Every coding agent keeps its own config files, its own idea of a "provider", and its own way of hiding what a session cost. Agentacle sits between your agents and your model providers:

```text
Claude Code / Codex CLI / Gemini CLI / IDE plugins
                    │
                    ▼
        Agentacle gateway (127.0.0.1 only)
   routing · protocol translation · guardrails · usage
                    │
                    ▼
  Anthropic · OpenAI-compatible · OpenRouter · DeepSeek · …
```

Your agents stay the official ones. Agentacle does not ship a new agent, does not patch the agents' binaries, and does not send your keys or prompts anywhere except the provider you chose.

## Features

| | |
|---|---|
| **Provider connections** | Add providers from built-in templates (DeepSeek, Bailian, Kimi, MiniMax, OpenRouter, SiliconFlow, Volcengine Ark, Anthropic) or any OpenAI-compatible / Anthropic-compatible endpoint. See [providers](docs/providers.md). |
| **Model plans** | Map agent roles (Sonnet / Opus / Haiku, reasoning, tools, fallback) to real models. Keep several plans per agent and switch the default in one click or per terminal. |
| **Local gateway** | Loopback-only reverse proxy with protocol translation between Anthropic Messages, OpenAI Chat Completions and OpenAI Responses, streaming included. |
| **Zero-touch CLI routing** | `agt claude`, `agt codex`, `agt gemini` launch the official CLIs through the gateway. Optional shims make plain `claude` / `codex` / `gemini` do the same. |
| **Usage analysis** | Token and cost breakdown by project, session, plan and provider, with per-request diagnostics and session traces. |
| **Guardrails** | Optional daily token budgets (global or per project) and a runaway-loop breaker. Off by default. |
| **Monitor widget** | A desktop "traffic light" shows which agent is working, waiting for approval, done or failed — with optional sound. |
| **Session center** | Browse local conversations, continue an idle one, or type into a terminal session bridged by `agt`. |
| **Safe by design** | API keys live in the OS keychain (encrypted fallback), every config write is backed up first, and the gateway only binds `127.0.0.1`. |
| **Migration** | One-click, read-only import of providers from CC Switch. UI in English, 简体中文 and 日本語. |

## Supported agents

| Agent | Gateway routing | Monitoring | Notes |
|---|---|---|---|
| Claude Code (CLI and IDE plugin) | ✅ | ✅ | Primary target |
| Codex CLI (and IDE plugin) | ✅ | ✅ | Chat Completions ⇄ Responses translation |
| Gemini CLI | ✅ | ✅ | |
| Claude Desktop (local Code, Windows) | ✅ | ✅ | Third-party inference profile |
| WorkBuddy | ✅ | ✅ | Custom model sync |
| DeepSeek Harness | Direct | ✅ | Provider sync and headless sessions |
| Cursor | — | Detection only | No safe config target yet |

Details and limitations: [docs/supported-agents.md](docs/supported-agents.md).

## Install

Windows is the primary platform; macOS and Linux builds are produced by the same release pipeline.

**Pre-built installers** are attached to each [GitHub release](https://github.com/yunbaozhou/agentacle/releases) (`<version>` is the release number, for example `1.0.0`):

| Platform | File |
|---|---|
| Windows x64 | `Agentacle_<version>_x64-setup.exe` |
| macOS Apple Silicon | `Agentacle_<version>_aarch64.dmg` |
| macOS Intel | `Agentacle_<version>_x64.dmg` |
| Linux | `Agentacle_<version>_amd64.AppImage`, `Agentacle_<version>_amd64.deb` |

The installers are not code-signed yet, so Windows SmartScreen and macOS Gatekeeper will ask for confirmation on first launch. Step-by-step instructions: [install guide](docs/user-guide/install-guide.md).

**From source:** see [Developing](#developing).

## Quick start

1. Open **Agents** and choose an installed tool. Reuse an existing connection or create one under **Provider connections** and select the agents that can use it.
2. In **Model plans**, choose the connection and model for each agent. Use **Quick setup** to prefill the first plan when only one connection and model are available. Review and save. A project override takes priority over the default for new CLI sessions.
3. Open a new terminal and run your agent through the gateway:

```bash
agt claude            # or: agt codex / agt gemini
```

That is all: the agent runs as usual, and its requests show up under **Diagnostics** and **Usage analysis**.

A longer walkthrough is in the [quick start guide](docs/quick-start.md).

## CLI

`agt` is installed next to the desktop app.

```bash
agt scan                      # detect installed agents
agt status                    # agents and the plan each one would launch with

agt claude                    # launch Claude Code through the gateway
agt claude list               # list launch plans
agt claude pick <plan>        # use a plan in this terminal only
agt claude set <plan>         # change the default plan

agt install-alias             # make plain `claude` / `codex` / `gemini` go through agt
agt uninstall-alias           # undo it
```

`codex` and `gemini` accept the same sub-commands. Anything after the sub-command is passed to the official CLI unchanged.

## Security and privacy

- The gateway binds `127.0.0.1` only, rejects non-loopback `Host` / `Origin` headers, and requires a per-session or per-install token.
- API keys are stored in the OS keychain (Windows Credential Manager, macOS Keychain, Linux Secret Service) with an encrypted local fallback. The database only stores references.
- The gateway does not store prompts or responses. Request logs keep short labels that you can turn off in settings.
- Agentacle has no account system, no telemetry and no cloud component.
- It does not bypass any provider's authentication, payment or usage limits. You bring your own keys.

More: [docs/security.md](docs/security.md) · [docs/project-attribution.md](docs/project-attribution.md) · report a vulnerability via [SECURITY.md](SECURITY.md).

## Documentation

| | |
|---|---|
| [Quick start](docs/quick-start.md) | First run, step by step |
| [Install guide](docs/user-guide/install-guide.md) | Installers, uninstall, upgrade, data locations |
| [Build guide](docs/user-guide/build-guide.md) | Building installers yourself |
| [Providers](docs/providers.md) | Built-in provider templates |
| [Supported agents](docs/supported-agents.md) | What works with which agent |
| [Architecture](docs/architecture.md) | Crates, request path, session center |
| [FAQ](docs/faq.md) | Common problems |

Most guides are currently written in Chinese; translations are welcome.

## Developing

Requirements: Rust (stable), Node.js 20+, npm, and the [Tauri v2 system prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
git clone https://github.com/yunbaozhou/agentacle.git
cd agentacle
npm ci --prefix apps/desktop

npm run desktop:dev        # desktop app with hot reload
cargo test --workspace     # Rust tests
```

Project layout:

```text
apps/
  cli/            agt — launches the official agent CLIs through the gateway
  desktop/        Tauri v2 + React desktop app
crates/
  core/           shared types
  gateway/        loopback gateway, protocol translation, guardrails
  store/          SQLite persistence
  secret_store/   OS keychain with encrypted fallback
  takeover/       PATH shims and shell aliases
  …               see docs/architecture.md
docs/             user and developer documentation
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full development workflow, and [docs/development.md](docs/development.md) for conventions.

## Community

- **Bugs and feature requests:** [GitHub Issues](https://github.com/yunbaozhou/agentacle/issues)
- **Questions and ideas:** [GitHub Discussions](https://github.com/yunbaozhou/agentacle/discussions)
- **Changes:** [CHANGELOG.md](CHANGELOG.md)

If Agentacle is useful to you, a star helps other people find it.

## License

Agentacle is free and open source under the [MIT License](LICENSE).

Agentacle is an independent project. It is not affiliated with, endorsed by or sponsored by Anthropic, OpenAI, Google or any other vendor mentioned here. Product names and logos are trademarks of their respective owners and are used only to identify compatible products.
