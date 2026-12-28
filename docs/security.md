# Security

## Secret Handling

- API keys are stored through `secret_store`.
- SQLite stores only secret references.
- Logs and command output must never include secret values.
- UI state should display masked values only.

## Config Mutation

Every write follows this sequence:

1. Detect the target config path.
2. Create a backup under `~/.agentacle/backups/{agentId}/{timestamp}`.
3. Write the new config to a temporary file.
4. Atomically replace the target where the platform allows it.
5. Return backup metadata with the result.

If the write fails, the backup is retained and the error is returned.

## Product Boundary

Agentacle does not bypass official payment, authentication, account limits, or licensing. It manages local developer-owned configuration.
