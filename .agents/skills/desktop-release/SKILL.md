---
name: desktop-release
description: Publish, verify, diagnose, or roll back an Aurelix Desktop release, including release CI, installer distribution, updater manifests, signing, and R2.
---

# Desktop release

## Authorization

Apply the [repository authorization rules](../../../AGENTS.md#authorization). `发布新版本` authorizes bumping and committing the authorized version and synchronizing that release commit to `origin/release`. Updating any other remote branch requires separate authorization. Ask when the required version or scope is unclear. Use the latest instruction for pending work. If the user narrows the request to `提交代码`, finish at the local commit. A runbook, prior pattern, or tool suggestion grants no additional authority.

## Procedure

Choose the section of the [release runbook](../../../docs/release-runbook.md) that matches the request.

- **Publish an authorized version.** Follow §§1 and 5 for the version source, preflight, release commit, and CI. Check the authorized version and the candidate commits before pushing to `origin/release`. Continue through CI, live updater verification, and applicable previous-client checks. Report any verification that remains pending.
- **Diagnose or verify a release.** Read §1 for the trigger, §2 for build targets, §3 for signing or publication configuration, §4 for storage and updater behavior, and §5 step 4 for live verification, selecting the sections that match the symptom. A diagnosis or verification request authorizes read-only checks.
- **Roll back.** Read §6 and use the requested version and scope. Updater manifest replacement and forward-fix publication require their corresponding authorization.
