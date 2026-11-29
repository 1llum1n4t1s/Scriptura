# Manual recovery (`scriptura recover`)

`scriptura recover --repo <path> [--apply] [--json]` lets you leave a maintenance record that stopped fail-closed (an outcome-unknown commit or push, an index that could not be restored, an interruption whose cause could not be determined, and so on) after you have checked the state yourself. CLI only: there is no admin UI button and no plugin skill.

- `--repo` is required. Settings are not read, so it also works for unregistered or paused repositories.
- Without `--apply` it only shows the record (phase, error, related commits, changed documents, paths left in the index, whether the interrupted worker has exited, the recorded HEAD and the current HEAD) and writes nothing. With no record, or a completed one, it prints "no record" and exits 0.
- `--apply` only deletes the record (marks it complete). It does not change the working tree, index, commits, refs, remote, settings or cursor, and does not re-run add, commit or push.
- It is refused (exit 1) while the interrupted worker is still running, another maintenance run holds the lock, an update is being applied, or the record has an unknown phase (written by a newer version). Without `--apply`, the reason is shown and it exits 0.
- Where the worker's exit cannot be checked (`pwsh` / `ps` unavailable), passing `--apply` counts as your confirmation; a warning is shown.
- Maintenance then resumes from the next push or `run-now`, treating the same push as a new run. A record that stopped while HEAD was ahead of the upstream keeps maintenance idle until you push or revert.
- `--json` prints `ok`, `repo`, `phase`, `error`, `commits` (`kind`, `sha`), `changedPaths`, `indexPaths`, `workerCheck`, `recordHead`, `currentHead` (null when unavailable), `applied` and `message`.
