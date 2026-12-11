# GitHub Actions

GitHub Actions is intentionally disabled in this repository’s Actions permissions
to avoid consuming the monthly hosted-runner allowance. This pauses all workflows,
including CI, binary builds and releases. Workflow definitions are retained for
future use; pushing changes does not re-enable Actions.

Re-enable Actions in the repository settings only when automated runner usage is
wanted again. The existing push and pull-request triggers will then apply.
Use the local validation commands in [CONTRIBUTING.md](../CONTRIBUTING.md) while
Actions is paused.
