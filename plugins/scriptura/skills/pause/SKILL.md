---
name: pause
description: Pause Scriptura automatic maintenance for this repository. Pause Scriptura.
disable-model-invocation: true
allowed-tools: Bash(scriptura pause *)
---

# Scriptura pause

Run `scriptura pause --json` and tell the user this repository is now excluded from watching (its root was added to `watch.exclude`; `changed` is false when it already was). Other repositories under the watched folders are not affected. Resume with `/scriptura:resume`. Settings are not deleted.

Reply in the language the user is writing in.
