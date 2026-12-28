# Project attribution

Agentacle records project identity beside each Gateway request so status and
token usage can be grouped without reading prompts or source files.

## Reliable attribution

`agt codex` and `agt claude` capture the caller's canonical working directory
when the agent starts. The directory path is used as the local project ID, and
the final directory component is used as its display name.

The desktop monitor also reads the official local session metadata under
`~/.codex/sessions` and `~/.claude/projects`. Only the session working
directory, session ID, and file modification time are read. Prompt and response
content is not retained by this scan. Working directories are normalized to their nearest
Git repository root, and sessions launched directly from the home directory are
ignored because they do not identify a project.

For Claude traffic routed through the desktop Gateway, the managed lifecycle
hook supplies the real session ID and working directory immediately before a
model request. The Gateway consumes that local context when the request arrives
and stores it with the request log. Explicit project headers still take
precedence. This context is used only for local attribution and is never added
to the upstream provider request. The attribution hook stays active while the
desktop Gateway is running, independently of whether the optional monitor
widget or tray status light is visible.

## Explicit Gateway context

Other local launchers can send these request headers:

- `x-agentacle-project-id`
- `x-agentacle-project-name`
- `x-agentacle-project-path`

The same values may be sent in the request `metadata` object using
`projectId`, `projectName`, and `projectPath`, including under
`metadata.agentacle`.

Requests without explicit context remain valid. They are stored and displayed
as unattributed instead of being guessed from prompt text. Existing request
logs are preserved by the incremental SQLite migration and remain
unattributed.

Project paths stay in the local Agentacle database. They are not sent to the
upstream model provider by the Gateway attribution layer.

## Claude permission prompts

When the desktop monitor is enabled, Agentacle installs narrowly scoped
Claude Code HTTP hooks for lifecycle events such as `PermissionRequest`,
`PostToolUse`, and `Stop`. The hooks post to the loopback-only Agentacle
Gateway so an approval dialog can immediately change the project state to
`waiting_for_permission`.

The receiver deserializes only the event name, session ID, working directory,
tool name, and notification type. Tool input, command text, prompts, responses,
and secrets are ignored. Agentacle backs up Claude settings before installing,
updating, or removing its hook entries and preserves unrelated user hooks.

A Claude `Stop` hook is only a candidate turn boundary and is not proof that the
agent needs user input to continue. `SessionEnd` is definitive. When Claude's
`Monitor` tool reports its fixed waiting/timeout control state, the project
remains running through a following `end_turn`; Agentacle does not retain the
command or debug output. Automatic retries and recoverable tool failures also
remain running; only user input or permission waits use the attention state.

## Taskbar status lights

The optional notification-area indicator uses the same filtered live snapshot as
the desktop widget. Its large split light uses the left side for Claude and the
right side for Codex; the on-screen widget uses that same fixed order. A transition
from active work to completed, failed, or cancelled flashes only the affected agent
for a finite window, then leaves the final status color solid. Resuming active work
ends the terminal alert immediately. The tooltip shows the most recent visible project and status
reason in the selected Agentacle language. No prompt or tool-input content is
rendered into the icon or tooltip.

## What the request log keeps from a conversation

The Gateway does not store prompts or responses. To make the log readable it
does store three short labels derived from each request:

- the conversation name and the turn name: the first line of the user's
  message, trimmed to 120 characters;
- the step label: what kind of step a request was and what it acted on (for
  example the tool name or a file name taken from a tool call).

These labels stay in the local database. Turning off **Settings > Session
center and guardrails > Label request logs with prompt text** replaces them
with fixed placeholders, so nothing typed by the user reaches the log; token
accounting and project attribution are unaffected. The switch applies to
sessions started afterwards.

## Session center

When the session link is on, `agt` keeps the current terminal screen of each
bridged session in memory so the desktop app can show it. The screen is never
written to disk and is only served to a caller holding that session's token.
