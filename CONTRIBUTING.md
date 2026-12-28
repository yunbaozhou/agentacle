# Contributing to Agentacle

Thanks for taking the time to contribute. Bug reports, fixes, new provider templates, agent integrations, translations and documentation are all welcome.

中文贡献者可以直接用中文提交 Issue 和 PR。

## Ground rules

- Be respectful. This project follows the [Code of Conduct](CODE_OF_CONDUCT.md).
- Security problems go through [SECURITY.md](SECURITY.md), not public issues.
- Agentacle manages configuration that the user owns. Contributions that bypass a vendor's authentication, payment or usage limits, share accounts, or collect user secrets will not be accepted.
- By contributing you agree that your work is licensed under the [MIT License](LICENSE).

## Getting set up

Requirements:

- Rust (stable toolchain)
- Node.js 20 or newer, and npm
- The [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS

On Debian / Ubuntu the system packages used by CI are:

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev \
  libxdo-dev libasound2-dev libdbus-1-dev pkg-config
```

Clone and run:

```bash
git clone https://github.com/yunbaozhou/agentacle.git
cd agentacle
npm ci --prefix apps/desktop
npm run desktop:dev
```

`npm run desktop:dev` picks a free port, starts Vite and launches the Tauri app with hot reload. Do not run `tauri dev` directly; the dev script keeps the port and `tauri.conf.json` in sync.

To work on the CLI on Windows, dot-source the helper once per terminal:

```powershell
. .\scripts\dev-setup.ps1
```

## Checks to run before opening a PR

These are the same checks CI runs:

```bash
# Frontend
node --test apps/desktop/scripts/session-runner.test.mjs
npm --prefix apps/desktop exec -- tsc --noEmit -p apps/desktop
npm --prefix apps/desktop run build

# Rust (the desktop crate needs the built frontend and a staged CLI binary)
cargo build -p agentacle-cli --bin agt
mkdir -p apps/desktop/src-tauri/resources/binaries
cp target/debug/agt apps/desktop/src-tauri/resources/binaries/   # agt.exe on Windows
cargo test --workspace
```

## Project conventions

The short version; [docs/development.md](docs/development.md) and [AGENTS.md](AGENTS.md) have the rest.

- **Secrets** never go into SQLite, logs, test snapshots, UI state dumps or error messages. Use `secret_store`.
- **Config writes** to an agent's own files always create a backup first and must be reversible.
- **New Tauri commands** need three edits: `permissions/agentacle.toml`, `capabilities/default.json`, and the `invoke_handler` list in `src/lib.rs`.
- **UI text** goes through i18n and ships in `en`, `zh` and `ja` (`apps/desktop/src/i18n/`).
- **Tests** use temporary directories and never touch real agent configuration.
- **Files are UTF-8 with LF line endings.** `.editorconfig` and `.gitattributes` enforce this. If you edit files from Windows PowerShell 5, pass `-Encoding utf8` explicitly; the default encoding corrupts Chinese text.

### Adding a provider template

Templates are JSON files under `apps/desktop/src-tauri/resources/provider_templates/<agent>/`. Copy an existing one, set the endpoint and preset models, bump the agent's number in `version.json`, and add the row to [docs/providers.md](docs/providers.md). Only use endpoints and model IDs documented by the provider.

### Adding an agent

Follow [docs/agent-integration-checklist.md](docs/agent-integration-checklist.md). Unknown config formats must return `unsupported` rather than guessing a write.

## Commits and pull requests

- Keep a PR to one logical change. Small PRs get reviewed faster.
- Use [Conventional Commits](https://www.conventionalcommits.org/) prefixes: `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`. A scope such as `feat(gateway):` is encouraged.
- Describe what changed and how you tested it. Add screenshots for UI changes.
- Update documentation and `CHANGELOG.md` when behavior visible to users changes.

## Reporting bugs

Open an issue with the bug report template. The most useful reports include the Agentacle version, OS, the agent and provider involved, what you expected, and what happened. Remove API keys and private paths from anything you paste.
