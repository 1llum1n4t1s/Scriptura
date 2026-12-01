---
name: resume
description: Resume Scriptura for this repository after it was paused. Resume Scriptura.
disable-model-invocation: true
allowed-tools: Bash(scriptura resume *)
---

# Scriptura resume

Run `scriptura resume --json` and tell the user this repository is no longer excluded (its root was removed from `watch.exclude`; `changed` is false when it was not excluded under exactly that path). Pushes made while it was excluded are not processed afterwards. If the command fails because a parent folder of the repository is excluded, report `error`: the exclusion of that parent must be removed instead (`scriptura watch exclude remove --path <parent>`, which widens the range). If the repository is still not maintained, the reason is usually that it is not under a watched folder or its branch is not a target branch; point the user to `/scriptura:status` and `/scriptura:setup` (`scriptura watch add --path <folder>`).

Reply in the language the user is writing in.
