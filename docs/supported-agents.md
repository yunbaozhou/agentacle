# Supported Agents

## MVP

| Agent | Detection | Config Read | Config Write |
| --- | --- | --- | --- |
| Claude Code | Conservative path scan | JSON/env-style files | Supported only for known files |
| Codex CLI | Conservative path scan | JSON/env-style files | Supported only for known files |
| Gemini CLI | Conservative path scan | JSON/env-style files | Supported only for known files |
| Cursor | Conservative path scan | JSON/env-style files | Unsupported unless a safe config target is found |
| WorkBuddy | `~/.workbuddy/settings.json` or `models.json` | Custom model array | Manual apply from a provider card |
| DeepSeek Harness | `dsh --version` or the Web profile in `$DSH_HOME/profiles/web` | Redacted provider count | Manual apply from a provider card |

### Claude Desktop local Code

The Session Center recognizes Claude Desktop's local Code index. It links a
record when its CLI session ID, transcript filename, and original working
directory match. History, Trace, and status use the shared Claude Code JSONL
transcript. Follow-ups use the existing Claude Code CLI with the applicable
Agentacle route or CLI login. Avoid sending from both clients at the same
time. Stop only cancels a turn started by the Session Center.

If the index has no match in recent local history, the Session Center shows
the entry with a read-only explanation. Open it in Claude Desktop and
refresh, or start a new conversation. Regular Claude chat, Cowork, and
remote Code sessions are outside this integration.

### Claude Desktop third-party inference on Windows

In **Settings → IDE plugin compatibility → Claude**, choose **Apply directly to Claude Desktop**.
Restart Claude Desktop to load the selected profile. Keep Agentacle running.
The profile lists gateway aliases for the default Claude runtime's configured
roles, with Sonnet first when present. The gateway resolves each role to the
actual provider model. Check the runtime for the upstream model and its
capabilities. Desktop can filter out non-Claude model IDs and leave Code
without a default model. Sync again after changing roles or the gateway port.
Gateway mode limits cloud environments and Remote Control. This setup does
not forward Session Center input to a running Desktop window or change CLI settings.

Agentacle creates a separate profile in `%LOCALAPPDATA%\Claude-3p\configLibrary`
with a local gateway token. The token remains in plaintext until Claude Desktop
encrypts it at launch with Windows secure storage. If storage is unavailable,
the token can remain in plaintext. Agentacle backs up the index and its own files
under `~/.agentacle/backups/claude-desktop/`. **Restore previous configuration**
returns to the original selection, including after repeated syncs. Changes to
the index or Agentacle profile block overwrites. Windows policy takes priority.
See [Claude Desktop configuration sources](https://claude.com/docs/third-party/claude-desktop/configuration-format).

### DeepSeek Harness

Open **Trace** from a chat message or filter the session log by **DeepSeek Harness**. Agentacle reads local headless transcripts, including existing sessions. Direct calls do not create gateway request logs. See the [integration checklist](agent-integration-checklist.md) for event mapping and regression tests.

Run `dsh web` once to create the default Web profile, then stop it before applying changes. The default home is `~/.dsh`. For a custom home, start Agentacle and Harness with the same absolute `DSH_HOME`.

In **Provider connections → DeepSeek Harness**, save a provider with its base URL, API key and models. Choose OpenAI Chat Completions, OpenAI Responses or Anthropic Messages.

- **Run plans** → **DeepSeek Harness** saves a provider and one enabled model. New chats use the project plan or default plan when available. You can override it with another plan or an individual model. The monitor lamp opens the corresponding chat.
- **Session center** → **New session** → **DeepSeek Harness** starts a project or temporary chat. Agentacle runs `dsh headless` with a temporary profile, passes the key in the child environment and sends text through stdin. Interactive approvals are unavailable. Native JSONL history lives in `~/.agentacle/harness/sessions` and can contain sensitive project data. Follow-ups use the same working directory and session ID. Web history is separate.
- **Web app** uses **Apply to Harness**. Restart `dsh web` and select a model. Harness connects directly to the provider. Applying again replaces this provider’s model list. Deleting a provider in Agentacle leaves its Harness copy in place.

The adapter updates `profiles/web/cordis.patch.yml` and stores the key in plaintext in `.credentials.yaml` under a provider-specific reference. Both files are backed up together under `~/.agentacle/backups/deepseek-harness/<timestamp-id>/config/`. Protect the backups as credentials. To recover, close Harness and restore both files from the same backup to their original locations. Missing files have empty baselines. YAML formatting and comments can change when saving. Custom profiles and executable YAML tags are unsupported.

### WorkBuddy

In the session center, direct send uses the CLI and may not appear in WorkBuddy’s task list. For a new conversation on Windows, enter a text draft and choose **New in WorkBuddy** to copy it to the system clipboard and open a new task. Verify the folder and model in WorkBuddy, paste the unchanged draft and send it there. Return to the draft in Agentacle within ten minutes. It switches to the new session only if the local client index and transcript identify a unique new task with the same directory and first message. Wait for WorkBuddy to finish before continuing. Canceling the wait preserves the draft and never sends it.

This uses the WorkBuddy 5.13.2 task link. The link includes the project directory and no message text. Agentacle only reads the native index. If the client changes the text, the history is masked or incomplete, or multiple tasks match, select the task from the conversation list. Existing CLI-only records are not imported.

For [WorkBuddy custom models](https://www.workbuddy.cn/docs/workbuddy/From-Beginner-to-Expert-Guide/Function-Description/Model), save an OpenAI Chat Completions provider with its base URL, API key and model IDs. Select **Apply to WorkBuddy** on the provider card, then select a model in WorkBuddy. Applying updates matching Custom IDs and adds new ones. Removing a provider or model in Agentacle leaves the WorkBuddy copy in place.

Use **Fetch models** to merge models returned by the provider with the draft. The eye button temporarily reveals a saved key for up to 30 seconds.

Gateway mode is selected by default. WorkBuddy uses a provider-specific local credential and the running gateway's loopback address. Keep Agentacle running and reapply if the gateway port changes. The gateway logs requests and uses the selected model unless an active default WorkBuddy plan for that provider overrides it. Configure reasoning, tool and fallback models in that plan.

Direct mode bypasses logging and routing and stores the provider key in `~/.workbuddy/models.json`. Backups in `~/.agentacle/backups/workbuddy/` may also contain plaintext keys. The first apply backs up an empty array if the model file does not yet exist.

Unknown formats must return `unsupported` instead of guessing writes.
