# Installation

### Plugin (recommended)

Installing it as a Claude Code plugin brings in the hook and skills (such as `/scriptura:setup`). Build: `xtask/`.

### Setup edition (auto-update)

`ScripturaApp-win-Setup.exe`, `ScripturaApp-osx-Setup.pkg`, or `ScripturaApp-linux-x64.AppImage` / `-arm64.AppImage` installs per user without administrator rights. Updates come from `https://scriptura-updates.kagayoi.com` (Velopack). Requires macOS 11+ on Apple Silicon or Linux with glibc 2.39+.

- **Registration is automatic** (at install on Windows; first launch without arguments on macOS / Linux): Claude Code's `settings.json` hook points at the Setup edition, replacing only Scriptura's own hooks. Windows uses exec form (needs Claude Code 2.1.139 or later; an older registration is switched on update); macOS and Linux keep a shell command.
- **Plugin conflict**: if `scriptura@*` is in `enabledPlugins`, the Setup edition does not register (it would run twice). After disabling the plugin, it registers on a launch without arguments or at the next logon.
- **Auto-update (on by default)**: after maintenance it checks at most once a day and only downloads. **It is applied only at logon** by `scriptura update-apply`, which checks the signer and that no hook or admin UI is running, otherwise waits for the next logon. The admin UI can also apply it. While an update is being applied, hook maintenance, "run now" and the automatic check do not start.

```powershell
scriptura update [--check]       # show setting / check now
scriptura update --auto off      # or on
scriptura update-apply           # apply a downloaded update
scriptura uninstall-setup [--apply]   # remove registration
```

macOS and Linux have no uninstaller: run `scriptura uninstall-setup --apply` before removing the `.app` / AppImage (Windows "Settings > Apps" does it automatically). `config.toml` and state stay.

### Standalone `install` / `connect` (advanced)

Build with Cargo, then run `scriptura install` and `scriptura connect claude-code --apply`. See [Standalone install](standalone-install.md) for the hook form, events, safe writes and worker login.
