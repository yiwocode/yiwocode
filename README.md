# YiwoCode

[简体中文](README.zh-CN.md) · [Documentation](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) · [Contributing](CONTRIBUTING.md)

The [official YiwoCode website](https://yiwocode.com/) is live at `yiwocode.com`. Cloudflare Pages publishes it from the [homepage repository](https://github.com/yiwocode/yiwocode-pages) on GitHub.

YiwoCode is a local-first, self-hosted workspace for managing coding agents. Run agents on your development machine, inspect their work from a browser, and continue the same conversation in a terminal.

**Local development preview.** Run `python3 -B build.py build` and start `build/target/<host>/debug/yiwocoded` (on Windows, `yiwocoded.exe`). The builder prints the host triple. Check readiness at `GET http://127.0.0.1:8443/api/v1/health`. Press Ctrl+C to stop. See [host requirements](CONTRIBUTING.md) and [configuration](https://github.com/yiwocode/yiwocode-docs/blob/main/operations/configuration.md). With the service stopped, the data directory owner can run the sibling `yiwo admin init` command in a terminal to set the first administrator password. To recover that account offline, use `yiwo admin recover`. Recovery revokes all of its logins and requires re-enrollment if a factor was bound. Use the same `--data-dir` for maintenance and startup. See [local setup and upgrade precautions](https://github.com/yiwocode/yiwocode-docs/blob/main/security/authentication.md). The loopback [HTTP API](https://github.com/yiwocode/yiwocode-docs/blob/main/protocol/http.md) supports password login, authenticated server discovery and logout. Use a trusted development host. MFA completion, temporary password changes and refresh still require the server library.

## First release

- One independent Rust server, an embedded Web client and a standalone Rust CLI.
- Native adapters for RPi, Pi, Claude Code, Codex, AGY and Grok. Additional agents can negotiate common capabilities via ACP.
- Concurrent sessions, explicit context transfer between providers, resumable event streams and tool approvals.
- File inspection, Git diffs, commits and isolated worktrees. A worktree separates files only.
- Linux x86_64 and ARM64, macOS Apple Silicon, Windows x64. Native desktop and mobile clients are planned for a later release.

## Trust model

Each server manages its own users and devices. Execution-capable users share a host account and must trust each other. Keep the default loopback binding unless the authentication, TLS and revocation checks in the [deployment plan](https://github.com/yiwocode/yiwocode-docs/blob/main/operations/deployment.md) pass. Treat source code, prompts and native agent credentials as sensitive.

## Start reading

See the [requirements](https://github.com/yiwocode/yiwocode-docs/blob/main/product/prd.md), [architecture](https://github.com/yiwocode/yiwocode-docs/blob/main/architecture/overview.md), [protocol](https://github.com/yiwocode/yiwocode-docs/blob/main/protocol/overview.md), [provider evidence](https://github.com/yiwocode/yiwocode-docs/blob/main/providers/compatibility.md) and [milestones](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md).

Licensed under [Apache-2.0](LICENSE). Third-party agents are installed separately.
