## What this changes

<!-- One or two sentences. Link the issue it closes, if any: Closes #123 -->

## How it was tested

<!-- Commands you ran, platforms you tried, screenshots for UI changes. -->

## Checklist

- [ ] `cargo test --workspace` passes
- [ ] `npm --prefix apps/desktop exec -- tsc --noEmit -p apps/desktop` passes
- [ ] New UI text is added to `en`, `zh` and `ja`
- [ ] New Tauri commands are registered in `permissions/agentacle.toml`, `capabilities/default.json` and `src/lib.rs`
- [ ] No secrets, tokens or private paths in code, tests, logs or screenshots
- [ ] Docs and `CHANGELOG.md` updated where behavior visible to users changed
