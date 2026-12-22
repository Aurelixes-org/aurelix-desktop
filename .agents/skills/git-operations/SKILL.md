---
name: git-operations
description: Commit, push, merge, or stash changes in the Aurelix Desktop repository when the user requests those Git operations outside the desktop release procedure.
---

# Git operations

Apply the [repository authorization rules](../../../AGENTS.md#authorization). Treat Git operations as separate grants. A runbook, prior pattern, or tool suggestion grants no additional authority. Ask if the required destination or scope remains unclear after inspecting the repository.

| User request | Authorized operation |
| --- | --- |
| `提交代码` | Stage the requested changes and create a local commit with a commit message. A later `提交代码` request with no other operations ends at the local commit, even after an earlier broader request. |
| `推送代码` | Push existing commits to the specified destination or the current branch's configured upstream. |
| Merge | Merge the requested source into the intended local target. A remote push requires separate authorization. |
| Stash | Save, apply, pop, or drop only the requested worktree changes or stash entries. |

Check the branch, worktree, index, and the relevant refs before acting. Preserve unrelated changes and confirm the resulting commit, ref, or stash state afterward. Before committing generated contract changes, run `./scripts/sync-contracts.sh --check`.
Never waiting for the results of the version release.
