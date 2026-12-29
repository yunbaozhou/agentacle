# Development

This page collects the conventions for working on Agentacle. For setup and the checks to run before a pull request, start with [CONTRIBUTING.md](../CONTRIBUTING.md). Building installers is covered in the [build guide](user-guide/build-guide.md).

## Running the app

```bash
npm ci --prefix apps/desktop      # once
npm run desktop:dev               # from the repository root
npm run desktop:dev:detached      # alternative for a short-lived terminal
```

`apps/desktop/scripts/dev.mjs` finds a free port starting at 1420, writes it to `.devport`, points `tauri.conf.json` at it, launches Tauri (which starts Vite) and restores `tauri.conf.json` on exit. Run the script rather than `tauri dev`, and do not edit `devUrl` by hand.

The detached command starts a background supervisor with hot reload. Use the main tray's Quit action to exit. On Windows, check `%APPDATA%\Agentacle\logs\desktop-dev.log` for launcher PIDs, ports and exit codes and `desktop-diagnostics.log` for app events. The launcher code belongs to the Tauri CLI wrapper. A missing shutdown record can also result from a forced stop or a development rebuild. Use the foreground command to see build errors.

| Change | What happens |
|---|---|
| React / TypeScript / CSS | Vite hot reload, no restart |
| Rust in `apps/desktop/src-tauri` or `crates/` | Incremental rebuild, app restarts |

The gateway prefers port 8788 and falls back to a random free port.

## Rules

- Read [AGENTS.md](../AGENTS.md) before changing code; it is the contract for both human and AI contributors.
- Add tests with every safety-sensitive change. Tests use temporary directories and never touch real agent configuration.
- UI strings live in `apps/desktop/src/i18n/{en,zh,ja}.json`; add all three.
- Keep agent-specific behavior inside adapters. UI code never touches an agent's config files directly; it calls Tauri commands.
- A new Tauri command needs a permission in `permissions/agentacle.toml`, an entry in `capabilities/default.json`, and registration in `src/lib.rs`.
- For new agents, follow the [integration checklist and DeepSeek Harness retrospective](agent-integration-checklist.md). Record unsupported capabilities and verification gaps.
- Run `cargo test --workspace` and the desktop checks before a release.

## Deeper notes

Design notes that are too detailed for this page live in [`.claude/docs/`](../.claude/docs): the gateway pipeline, token tracking, the provider model, PATH shims, the NSIS installer hooks, the session center, and compatibility with data from earlier product names.

## Encoding

All text files are UTF-8 and use LF line endings on every platform (`.gitattributes` enforces this). The only file with a BOM is `scripts/build-installer.ps1`, which Windows PowerShell 5 needs in order to read its Chinese messages. Windows PowerShell 5 reads and writes files in the system code page by default, which silently corrupts Chinese text; pass `-Encoding utf8` to `Get-Content` / `Set-Content`, or use PowerShell 7.
