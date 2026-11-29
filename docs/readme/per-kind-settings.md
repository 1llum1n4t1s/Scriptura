# Per-kind settings (`[kinds.<id>]`)

Read only from `config.toml`; all optional, unknown keys rejected. A custom id is lowercase letters, digits and `-`, starting with a letter, at most 32 characters (`new` reserved).

| Key | Description |
| --- | --- |
| `paths` | Custom only, required: 1 to 10 relative paths (`md` / `markdown` / `mdx` / `txt` / `rst` / `adoc`). `.git`, built-in targets, `exclude` matches, and duplicates are rejected. |
| `guidance` | Custom only, required: purpose (at most 1000 characters). |
| `create_if_missing` | Whether a missing target may be created (built-in true, custom false). |
| `template` | `"builtin"` / `"none"` / `"templates/<name>.md"` under the settings folder (at most 16 KiB; invalid skips the run). Used only when creating. |
| `max_chars` / `max_bytes` | Limits on the document (characters and bytes); if both are set, both apply. A missing key means no limit, for every kind including `agents`. A new `config.toml` is written with `max_chars = 3000` under `[kinds.agents]` and `[kinds.design]`, and a custom kind created in the admin UI starts at 3000; existing configs keep what they wrote. `[defaults]` values take precedence. The kind edit screen has fields for them (not for `changelog`); saving a blank field removes the key. |
| `allow_split` | Whether detail may be split out of the parent document (default: off for `readme`, on for other kinds; cannot be set for `changelog`). A config with this key cannot be read by 1.0.21 or earlier. |
| `split_dir` | Where overflow detail may move (default `docs/<id>`; up to 20 files; only with `allow_split` on and a limit). |
| `instructions` | Extra instructions (at most 2000 characters); cannot change paths or safety rules. |
| `language` | Document language (`ja`, `en-US`, ...); default follows the existing document. |
| `required_headings` | Headings checked after maintenance (at most 20). |

### Splitting off

For a kind with `allow_split` off, existing split files (the `split_dir` you set, otherwise the tracked `*.md` files directly under `docs/<id>`) are merged back into the parent document and deleted by the next maintenance. `agents` is merged back even when the result is large. The admin UI's kind edit screen has an "Allow splitting" checkbox, and `docs list` / `docs show --json` report `allowSplit`. To keep splitting `README.md`, set `allow_split = true` under `[kinds.readme]`.
