# Document kinds

Maintained documents are "kinds" (admin UI: Settings > Documents).

| Kind | Target | Default |
| --- | --- | --- |
| `agents` / `design` / `readme` | `AGENTS.md`, `DESIGN.md`, root `README.md` | Enabled |
| `changelog` | Root `CHANGELOG.md` | Opt-in |
| Custom (`[kinds.<id>]`) | Fixed `paths` (up to 20 kinds) | Only when listed |

Kinds are listed in `defaults.documents` (per repository: `documents`) by file name or id.

### Per-kind settings

Each kind can set targets, purpose, template, limits, splitting, extra instructions, language and required headings under `[kinds.<id>]` in `config.toml`. See [Per-kind settings](per-kind-settings.md), including how split files are merged back when splitting is off.

### Post-maintenance checks

Rust checks limits, headings, and released CHANGELOG immutability in every mode. The only limits are the `max_chars` / `max_bytes` you set; a kind with none has no limit, `agents` included (there is no hidden built-in size check). Limit or heading violations trigger up to two reruns, then commit and push with a warning. A changed released CHANGELOG entry discards the output without committing.

### Timing (`[kinds.<id>.timing]`)

| Key | Description |
| --- | --- |
| `when` | `push` (default) / `release` (a tag matching `release_tag`, default `v*`, has no `CHANGELOG.md` section) / `manual` (only `run-now`) |
| `paths` | Globs; due only if a changed path in the push range matches |
| `min_interval_hours` | Minimum interval since last completion (0 to 720) |

Conditions are ANDed and evaluated only on a new push or `run-now` (which ignores timing).

### CHANGELOG maintenance (`[kinds.changelog.changelog]`)

- Each push updates only `Unreleased`; changing released sections is a violation.
- `on_release = "promote"` (default) moves `Unreleased` into the new tag's section; `ignore` does not.
- `backfill = "tags"` (default) builds sections from tags when the file is missing (`backfill_max_releases` 1 to 50, default 20; `backfill_max_commits` 1 to 1000, default 300); `none` does not.
- A tag-only push is detected on the next branch push.
