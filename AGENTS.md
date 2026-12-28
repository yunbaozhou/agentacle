# Agentacle Agent Rules

These rules are the project contract for every AI coding agent (and human contributor) working in this repository.

## Read Order

1. Read `AGENTS.md`.
2. Read `README.md` and the relevant files under `docs/`.
3. Inspect the current implementation before changing code.
4. Prefer small, reversible changes with tests.

## Product Boundaries

- Agentacle is a local, compliant configuration manager for AI coding agents.
- Do not implement account cracking, paid-limit bypassing, stolen account sharing, or quota abuse.
- Do not upload secrets unless the user explicitly enables a future end-to-end encrypted sync feature.

## Security Rules

- Never store API keys in plaintext in SQLite, logs, test snapshots, command output, UI state dumps, or error messages.
- SQLite may store only secret references such as `account:<id>:api_key`.
- Secret values must go through `secret_store`.
- Every config mutation must create a backup first.
- A failed config write must leave a recoverable backup and return a structured error.
- Do not guess destructive writes for agents whose config format is unknown. Mark the adapter operation as unsupported.

## Architecture Rules

- Desktop UI and CLI call `agentacle_core`; they must not directly mutate third-party agent config files.
- New agent support must be implemented through `AgentAdapter`.
- Keep provider/account/config types in core-level crates so future router, plugin, cloud, and team features can reuse them.
- Keep local router, cloud sync, team permissions, audit logs, and usage billing out of MVP code unless the user explicitly asks.

## Language And UX

- UI copy must be i18n-ready and ship with Chinese and English text.
- Code identifiers, Rust types, internal interfaces, and comments use English.
- Comments should explain non-obvious safety or compatibility decisions, not restate code.

## Testing Rules

- Add focused tests for path expansion, backups, secret redaction, account CRUD, adapter behavior, and config rollback.
- Tests must use temporary directories and must not touch real user agent config.
- CLI tests must verify secrets are not echoed.

## Frontend Rules

- Agentacle is an operational developer tool. Prefer compact, scan-friendly layouts over marketing hero sections.
- Use stable dimensions for status tiles, tables, toolbars, and buttons.
- Use one restrained accent color and consistent radius tokens.
- Include loading, empty, and error states for core panels.
