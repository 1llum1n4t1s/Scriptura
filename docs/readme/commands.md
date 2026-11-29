# Commands

All commands except `ui` accept `--json` (one JSON object). Exit code 0 is success; 1 is a user error or refusal. Output contains no secret values.

| Command | Description |
| --- | --- |
| `enable --repo <path> [--branches a,b] [--documents AGENTS.md,README.md]` | Registers and enables a repository (documents are then committed and pushed automatically), or re-enables one stopped by the settings migration. A remote, a branch and an upstream are required; `--branches` defaults to the current branch. `--documents` takes built-in kinds (case-insensitive) and custom kind ids. |
| `disable --repo <path>` | Removes the registration. |
| `pause [--repo <path>]` / `resume [--repo <path>]` | Pause / resume (the cwd's repository if `--repo` is omitted). |
| `status` | Shows installation state, settings, registrations (`paused`, `migratedFrom`), worker settings, `legacy` (old-format settings) and `setup` (Setup edition). `installedVersion` comes from `install.json`; `installForm` is `setup`, `standalone` or `other`. |
| `doctor [--verify]` | Diagnoses the environment and settings. |
| `run-now [--repo <path>] [--documents <id,...>]` | Runs maintenance once now (timing ignored) and commits and pushes as usual; refused while a Setup edition update is being applied. **Note**: a run narrowed with `--documents` also advances the processed position, so other kinds are skipped for that push. |
| `recover --repo <path> [--apply] [--json]` | Shows, and with `--apply` deletes, a maintenance record that stopped fail-closed, after you have checked the state yourself. See [Manual recovery](recover-command.md). |
| `docs list [--repo <path>]` / `docs show <id> [--repo <path>]` | Lists document kinds / shows one (enabled, targets, limits, timing, template, last completion). Read-only. |
| `ui [--port <n>] [--no-open] [--tray]` / `ui --autostart on\|off` | Launches the [admin UI](admin-ui-scriptura-ui.md) / switches resident-at-logon (Setup edition). No `--json`. |
| `connect claude-code [--apply] [--executable <absolute path>]` / `--remove [--apply]` | Registers the settings.json hook / removes only Scriptura's hook. Preview without `--apply`. See [Standalone install](standalone-install.md). |
| `update [--check] [--auto on\|off]` | Shows the Setup edition's auto-update state / checks and downloads now / switches auto-update. |
| `update-apply` | Applies a downloaded update after verifying the signer, only if no other Scriptura process runs (started at logon). Prints one JSON line with `status` (`untrusted` exits 2). |
| `uninstall-setup [--apply]` | Removes the Setup edition's registration (hook and logon apply). Preview without `--apply`. |
| `install` / `hook` | Places it at the install location (advanced) / runs as the hook (not called directly). |
