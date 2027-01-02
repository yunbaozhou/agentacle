# Architecture

Agentacle uses shared Rust crates so the CLI and the Tauri desktop app run the same rules.

## Layers

- `apps/desktop`: React UI and Tauri commands.
- `apps/cli`: `agt`, which launches the official agent CLIs.
- `crates/core`: shared types (providers, runtimes, monitor protocol, runtime options, session link).
- `crates/store`: SQLite store (WAL, versioned schema) for providers, models, runtimes and request logs.
- `crates/gateway`: loopback gateway: inbound guard, request pipeline, protocol translation, guardrails.
- `crates/session_bridge`: runs an agent inside a PTY so the session center can read and type into it.
- `crates/secret_store`: operating system secret storage with an encrypted fallback.
- `crates/agent_registry`: platform-specific detection of installed agents.
- `crates/agent_adapters`, `crates/config_manager`, `crates/backup_manager`: read an agent's own config file, validate it, and replace it only after a backup (WorkBuddy model sync).
- `crates/takeover`: PATH shims / shell aliases that route `claude`, `codex`, `gemini` through `agt`.
- `crates/template`: built-in provider templates.

## Request path

```text
agent CLI -> agt (per-session gateway, random token)  -> provider
IDE plugin -> desktop gateway (per-install key, :8788) -> provider
WorkBuddy  -> desktop gateway /workbuddy/v1 (per-provider binding) -> provider
```

Every request passes the same pipeline: attribute -> resolve runtime -> check ->
policy (guardrails) -> forward -> usage -> log. See `.claude/docs/gateway.md`.

## Session center

Open the session center from the main sidebar or directly from an item in the
workbench. Its overview compares gateway usage with the previous period up
to the same local time. Activity and resource rankings load on separate tabs.
Usage analysis and the overview reuse the same request cache and measured
token accounting. When the client supplies a native thread UUID, the gateway
records it as `thread:<uuid>` in the existing correlation field so a launcher
can serve multiple conversations without conflating their titles. The workbench checks
monitor status at a lower rate than the live widget. The session center owns conversation history,
search, grouping, and new conversations.

The session center is its own window. It lists local conversations from the
agents' transcripts and can continue one in two ways: by starting the official
CLI on an idle conversation, or, when the conversation is running in a
terminal that `agt` bridges, by typing into that terminal (messages,
approvals, interrupt). `agt` runs the agent inside a PTY, exposes two
token-protected control routes on the session's own gateway, and publishes a
descriptor file; it ties the terminal to a conversation only by the id the
agent itself reports. The token never reaches the web view. See
`.claude/docs/session-center.md`.

## Provider connections

A connection owns one endpoint, credential reference, and model list. It can be
assigned to several agents; runtime plans and defaults are still per agent.
Existing connections retain their original assignments and references after
upgrade. An agent cannot be removed from a connection while a runtime plan for
that agent uses it.

## Dependency direction

Apps depend on crates; crates depend only on `core` (and `store` on
`secret_store`, `session_bridge` on `gateway`). UI code never touches agent
config files directly: it calls Tauri commands.
