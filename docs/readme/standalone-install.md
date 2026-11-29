# Standalone install and `connect` (advanced)

Run `cargo build --release`, then `scriptura install` and `scriptura connect claude-code --apply` (omit `--apply` to preview). It registers the install path in the `settings.json` hook (`CLAUDE_CONFIG_DIR` or `~/.claude`), replacing only Scriptura's own hooks.

- **Hook form**: on Windows the hook is registered in exec form (`command` is an absolute path with `/` separators, `args` is `["hook"]`), so it needs no Git Bash but needs Claude Code 2.1.139 or later; run `connect claude-code --apply` again to switch an existing registration. On macOS and Linux it is a shell command (`"<path>" hook`) and works with any version.
- **Safe writes**: if `settings.json` is a symlink, the target is rewritten and the link kept. If the file changes during the write, nothing is written and an error is returned (run it again). It backs up to `settings.json.scriptura-backup` first; broken JSON is not rewritten.
- **Events**: PostToolUse and PostToolUseFailure for Bash / PowerShell commands matching `Bash(* push*)` / `PowerShell(* push*)`, plus SessionStart on `startup` / `resume`. They are asynchronous and wait up to 25 minutes for another maintenance run. A push outside Claude Code is picked up when a session next starts in that repository. The old per-turn Stop hook migrates the user-level `settings.json` once; with the plugin enabled, it is only removed.
- When moving to the plugin, run `scriptura connect claude-code --remove --apply`.
- The worker does not inherit the desktop session's relay settings, so run `claude auth login` in the standalone CLI first. The CLI is `worker.claude_path`, otherwise `claude` on PATH (on Windows also the Claude desktop app's).
