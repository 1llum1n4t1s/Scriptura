[日本語](README.ja.md) | **English** | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | [Português (Brasil)](README.pt-BR.md)

# Scriptura

Scriptura maintains `AGENTS.md` / `DESIGN.md` / `README.md` (opt-in: `CHANGELOG.md`, except in repositories you mark as websites; custom kinds) after you push to repositories under the folders you watch. Claude Code hooks start it; the worker is the Claude Code CLI with your own authentication (each run sends contents to Anthropic and is charged).

## Install

- **Plugin** (recommended): hook plus skills such as `/scriptura:setup`.
- **Setup edition**: `ScripturaApp-win-Setup.exe` / `-osx-Setup.pkg` (Apple Silicon, macOS 11+) / `-linux-x64|arm64.AppImage` (glibc 2.39+), per user. It registers the hook itself (not while the `scriptura@*` plugin is enabled) and auto-updates, applying only at logon. Use `scriptura update [--check] [--auto on|off]`; run `uninstall-setup --apply` before removing it on macOS / Linux.
- **Standalone**: `cargo build --release`, `scriptura install`, `scriptura connect claude-code --apply`, then `claude auth login`. Windows hooks use exec form (Claude Code 2.1.139+).

## Use

```powershell
scriptura watch add --path D:\Dev   # watch every repository under this folder
```

Nothing runs until a watch folder is set. A repository is in scope when its root is under a watch folder, not under an exclusion (`watch exclude add --path <folder>`), and on a target branch (`main` and `master` by default; `watch branches set <branch>...`). Folders are not scanned, and pushes made before a scope-expanding change are skipped. Then each push updates the documents, and Scriptura commits and pushes them only if checks pass: the worker changed nothing else, required headings, released CHANGELOG sections unchanged, and the `max_chars` / `max_bytes` you set (none means no limit; a new config writes 3000 for AGENTS and DESIGN).

**Websites** (`[kinds.changelog.changelog]` `skip_sites`, on when absent, and `sites`): sites are not detected. Mark or unmark a repository on its detail page in the admin UI, or list its root in `sites` (absolute paths, at most 64, not a parent of a watch folder); hand edits apply without confirmation. While the `changelog` kind and `skip_sites` are on, a marked repository in watch scope (not a submodule) gets no CHANGELOG, and **a tracked root `CHANGELOG.md` is deleted** in the maintenance commit and push. Files with uncommitted or staged changes and untracked ones are kept (with a notice on every push unless ignored). If maintenance fails, the file is restored from HEAD (sometimes only at the next maintenance). The deleting run also processes the enabled AGENTS, README and DESIGN (except `when = manual`). The admin UI asks for confirmation before changes that can delete a file.

Other commands (`--json` except `ui`): `watch list|add|remove|exclude|branches`, `pause` / `resume` (add or remove an exclusion), `status`, `doctor [--verify]`, `run-now [--documents <id,...>]`, `docs list|show`, `recover --repo <path> [--apply]` (clears a fail-closed record after you check the state), `ui [--tray]`. `run-now --documents changelog` is refused in a website repository.

## Settings

`config.toml` in `%LOCALAPPDATA%\Scriptura`, `~/Library/Application Support/Scriptura` or `~/.config/scriptura` (override: `SCRIPTURA_CONFIG` / `SCRIPTURA_HOME`), never from a repository. Broken or too-new settings mean "do nothing". Saves are `schema = 4` (`[watch]` `folders` / `exclude` / `branches`), with history in the state folder; schemas 1-3 are converted on load and their repository registrations are dropped, so run `scriptura watch add --path <folder>` after updating.

`[kinds.<id>]` sets `paths`, `guidance`, `template`, limits, `allow_split` (off for README), `split_dir`, `split_hint_percent` (0 or 50/60/70/80/90; default 80; also the basis for merging split files back into a roomy parent document, where 0 counts as 80), `instructions`, `language`, `required_headings` and `[timing]` (`when`, `paths`, `min_interval_hours`). Sensitive files (`.env*`, keys, `.git/config`) are denied to the worker under `restricted`; `exclude` adds patterns. Configs with `split_hint_percent` need 1.0.23+, and those with `skip_sites` or `sites` need 1.2.6+.

The admin UI (`scriptura ui`, `127.0.0.1` only, 9 languages) edits settings, history and diagnostics.

## Not verified

macOS / Linux paths and tray mode are only partly verified; Linux has no tray.
