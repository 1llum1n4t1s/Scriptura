---
name: setup
description: Choose the folders Scriptura watches (with a confirmation). Enable Scriptura document maintenance for the repositories under a folder.
disable-model-invocation: true
allowed-tools: Bash(scriptura watch *)
---

# Scriptura setup

This chooses the folders Scriptura watches. Repositories are not registered one by one: after a push in any Git repository under a watched folder (and on a target branch, `main` and `master` by default), the documents are maintained. Because it has side effects, always proceed in this order.

1. Explain the following to the user.
   - Documents are committed and pushed automatically: after every push to a target branch, the worker updates the documents and Scriptura commits and pushes them to that branch right away. Nothing is held back for review. A repository needs a remote and an upstream; without them nothing is pushed.
   - Every repository under the folder is covered, including ones created later. Pushes made before the folder was added are not processed.
   - Data sent: the repository contents the worker reads are sent to Anthropic using the user's own Claude authentication.
   - Cost: for each push, a Sonnet worker normally runs once; if a size limit or required heading is still violated, it is rerun up to twice to fix only the violations. All runs together stay within the time limit (`worker.timeout_secs`).
2. Decide the folder with the user: the repository root of the current directory, or a parent folder that holds several repositories. It must be an absolute path to an existing folder. Obtain the user's explicit yes in chat for that exact folder. If it is missing or ambiguous, run nothing and stop.
3. Only after that, run the following.

```
scriptura watch add --path <folder> --json
```

Do not run `scriptura enable`; it was removed and the CLI refuses it. To stop watching a folder use `scriptura watch remove --path <folder> --json`; to keep one repository out of a watched folder use `/scriptura:pause`. To change the target branches use `scriptura watch branches set <branch>... --json` (`scriptura watch branches reset` returns to `main` and `master`). Run these only when the user asks. `scriptura watch list --json` shows the current range.

By default three kinds of documents are maintained: AGENTS.md / DESIGN.md / README.md. CHANGELOG.md and custom kinds are opt-in through the configuration file or the management screen, not through this command.

4. Briefly summarize the resulting JSON (`ok`, `changed`, `watch.folders`, `watch.exclude`, `watch.effectiveBranches`, `configPath`, and `error` on failure). On failure, report the content of `error` and, if needed, point the user to `/scriptura:doctor`.

Reply in the language the user is writing in.
