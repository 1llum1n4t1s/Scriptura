[日本語](README.ja.md) | **English** | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | [Português (Brasil)](README.pt-BR.md)

# Scriptura

Scriptura maintains `AGENTS.md` / `DESIGN.md` / `README.md` (opt-in: `CHANGELOG.md`, except in repositories you mark as websites; custom kinds) after you push to repositories under the folders you watch. Claude Code hooks start it; the worker is the Claude Code CLI with your own authentication (contents are sent to Anthropic and usage is charged on each run).

## Install

- **Plugin** (recommended): hook plus skills such as `/scriptura:setup`.
- **Setup edition**: `ScripturaApp-win-Setup.exe` / `-osx-Setup.pkg` (Apple Silicon, macOS 11+) / `-linux-x64|arm64.AppImage` (glibc 2.39+), per user. It registers the hook itself (not while the `scriptura@*` plugin is enabled) and auto-updates, applying only at logon. Use `scriptura update [--check] [--auto on|off]`; run `uninstall-setup --apply` before removing it on macOS / Linux.
- **Standalone**: `cargo build --release`, `scriptura install`, `scriptura connect claude-code --apply`, then `claude auth login`. Windows hooks use exec form (Claude Code 2.1.139+).

## Use

```powershell
scriptura watch add --path D:\Dev   # watch every repository under this folder
```

Nothing runs until a watch folder is set. A repository is in scope when its root is under a watch folder, not under an exclusion (`watch exclude add --path <folder>`), and on a target branch (`main` and `master` by default; `watch branches set <branch>...`). Folders are not scanned, and pushes made before a scope-expanding change are skipped. Then each push updates the documents, and Scriptura commits and pushes them only if checks pass: the worker changed nothing else, required headings, released CHANGELOG sections unchanged, and the `max_chars` / `max_bytes` you set (none means no limit; a new config writes 3000 for AGENTS and DESIGN).

**Websites** (`[kinds.changelog.changelog]` `skip_sites`, on when the key is absent, and `sites`): Scriptura does not detect sites. You mark a repository as a website on its detail page in the admin UI (and can unmark it there), or list its root in `sites` (absolute paths, at most 64; a parent of a watch folder is invalid, the watch folder itself is allowed); there is no CLI command. A hand edit takes effect from the next maintenance without any confirmation. It applies only while the `changelog` kind is enabled, `skip_sites` is on, and the repository is marked and in watch scope (not a submodule). Then no CHANGELOG is created or appended to, and a tracked root `CHANGELOG.md` is deleted in the normal maintenance commit and push; a tracked one with uncommitted or staged changes, or an untracked one that is not ignored, is kept and you are notified on every push; an ignored one is kept. If the maintenance fails, the file is restored from HEAD, in some cases only at the next maintenance. Files such as `packages/*/CHANGELOG.md` are not touched. The run that deletes it also processes the enabled AGENTS, README and DESIGN (except those with `when = manual`) regardless of timing, without the rules that require a CHANGELOG link or entry. In the admin UI, marking that would delete a file, turning `skip_sites` from off to on, saving the CHANGELOG kind back into the maintained documents, and a history restore that adds `sites` or re-enables CHANGELOG or `skip_sites` ask for a second confirmation.

Other commands (`--json` except `ui`): `watch list|add|remove|exclude|branches`, `pause` / `resume` (add or remove an exclusion; `enable` / `disable` were removed), `status`, `doctor [--verify]`, `run-now [--documents <id,...>]`, `docs list|show`, `recover --repo <path> [--apply]` (clears a fail-closed record after you check the state), `ui [--tray]`. `run-now --documents changelog` is refused in a website repository.

## Settings

`config.toml` in `%LOCALAPPDATA%\Scriptura`, `~/Library/Application Support/Scriptura` or `~/.config/scriptura` (override: `SCRIPTURA_CONFIG` / `SCRIPTURA_HOME`), never from a repository. Broken or too-new settings mean "do nothing". Saves are `schema = 4` (`[watch]` `folders` / `exclude` / `branches`), with history in the state folder; schemas 1-3 are converted on load and their repository registrations are dropped, not migrated, so run `scriptura watch add --path <folder>` after updating.

`[kinds.<id>]` sets `paths`, `guidance`, `template`, limits, `allow_split` (off for README), `split_dir`, `split_hint_percent` (0 or 50/60/70/80/90; default 80), `instructions`, `language`, `required_headings` and `[timing]` (`when`, `paths`, `min_interval_hours`). Sensitive files (`.env*`, keys, `.git/config`) are denied to the worker under `restricted`; `exclude` adds patterns. A configuration that writes `split_hint_percent` cannot be read by 1.0.22 or earlier, and one that writes `skip_sites` or `sites` cannot be read by 1.2.5 or earlier.

The admin UI (`scriptura ui`, `127.0.0.1` only, 9 languages) edits settings, history and diagnostics.

## Not verified

macOS / Linux paths and tray mode are only partly verified on hardware; Linux has no tray.
