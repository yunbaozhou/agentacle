# Changelog

All notable changes to Agentacle are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.0] - 2026-12-28

First open-source release, under the MIT License.

### Added

- Desktop app (Tauri v2 + React) and the `agt` CLI.
- Model connections with built-in provider templates and custom OpenAI-compatible / Anthropic-compatible endpoints.
- Launch plans that map agent roles to models, switchable per agent or per terminal.
- Loopback gateway with inbound guard, protocol translation (Anthropic Messages, OpenAI Chat Completions, OpenAI Responses), streaming and fallback.
- Usage analysis, request diagnostics and session traces.
- Guardrails: daily token budgets and a runaway-loop breaker.
- Monitor widget, tray status light and the Monitor Status Endpoint Protocol (MSEP).
- Session center with native follow-ups and bridged terminal sessions.
- Integrations for Claude Code, Codex CLI, Gemini CLI, Claude Desktop (local Code), WorkBuddy and DeepSeek Harness.
- Read-only provider import from CC Switch.
- English, Simplified Chinese and Japanese UI.
- Open-source project files: contributing guide, code of conduct, security policy, issue and pull request templates.

### Changed

- All features are available to everyone. The earlier trial, activation and tiering system has been removed.

[Unreleased]: https://github.com/yunbaozhou/agentacle/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/yunbaozhou/agentacle/releases/tag/v1.0.0
