---
name: status
description: Show the current Scriptura state (watched folders, exclusions, target branches). Show Scriptura status.
allowed-tools: Bash(scriptura status *)
---

# Scriptura status

Read-only. Run `scriptura status --json` and summarize the output JSON. Look at `config.state` (missing / invalid / ok), `legacy` (non-null when the settings file is still in the old format and was converted on read; repository registrations of the old format are not carried over, so `legacy.stopped` registrations were dropped and folders must be added again with `scriptura watch add --path <folder>`), `watch` (`folders` = watched folders, `exclude` = excluded folders, `effectiveBranches` = target branches; nothing is maintained while `folders` is empty) and `worker`. When `config.state` is `invalid`, report `config.error`. Do not guess facts that are not in the JSON (such as the result of the latest run).

Reply in the language the user is writing in.
