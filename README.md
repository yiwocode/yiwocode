# YiwoCode

[简体中文](README.zh-CN.md) · [Documentation](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) · [Contributing](CONTRIBUTING.md)

The [homepage repository](https://github.com/yiwocode/yiwocode-pages) will host the source for the project website and release announcements published through Cloudflare Pages.

YiwoCode is a local-first, self-hosted workspace for managing coding agents. Run agents on your development machine, inspect their work from a browser, and continue the same conversation in a terminal.

**Workspace initialization.** Run `python3 -B build.py ci` from a product checkout to build and check the server library. See [Contributing](CONTRIBUTING.md) for host requirements. There is no executable, published installer or running service yet. Commands in the design documents illustrate the intended interface.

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
