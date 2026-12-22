# YiwoCode contributor instructions

Manage three independent Git repositories. The root holds the product, `docs/` holds the design and task ledger, and `pages/` holds the public project homepage and release announcements. Check status and remotes separately. Never stage a nested checkout in the parent. See [Contributing](CONTRIBUTING.md) for setup.

Read [the decision index](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md), the relevant ADRs and [the task list](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md) before editing. Follow [the workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md). Keep the change small, preserve unrelated work and report any unverified behavior.

For Rust work, read the [Rust engineering standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/overview.md) and the sections for the affected boundaries before editing. Use the local `docs/development/rust/` directory when available. Keep domain rules independent of frameworks, preserve typed error sources and make authorization, transaction and recovery boundaries explicit.

## Independent Agent review

- For every task, including documentation, tests, tooling and releases, delegate review to a separate Agent with a fresh context who took no part in the changes. Give the reviewer the original requirements, acceptance criteria, repository bases, full diffs including new files and actual test evidence. Reviewers inspect the changes read-only and do not delegate another review of the review itself.
- Follow the [review workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md). Require a separate risk assessment for sensitive work. The author addresses findings and reruns checks. Ask the independent Agent to verify fixes and review any changed scope.
- For Rust changes, apply the [review checklist](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/anti-patterns.md) to the actual call paths. Check failure effects and redaction as well as the successful path.
- Record the reviewer, reviewed revisions, findings, verification and explicit approval in the task ledger. Never self-approve, merge or mark a task Done without independent approval of the final changes. If no reviewer is available, record the blocker. Approval grants no permission to commit, push or publish.

## Language

- Use English for identifiers, all code comments including rustdoc and JSDoc, diagnostics written by developers, and all project-authored Git and GitHub records. This includes commits, branches, issues, pull requests, reviews, discussions, workflow annotations and releases.
- Documentation files may use Chinese. Product localization, user content and raw provider output retain their intended languages. Write GitHub summaries of documentation changes in English.

## Boundaries

- P0 ships the independent Rust server, Web client and full Rust CLI. P1 uses Rust with GPUI on desktop, Swift on Apple mobile platforms and Kotlin on Android. Never package the Web client as an app.
- Use native adapters for RPi, Pi, Claude Code, Codex, AGY and Grok. Additional agents use negotiated ACP capabilities. Keep the client protocol independent of both.
- Enforce authorization on the server, including subscriptions, replay and queued operations. Protect native credentials. A shared execution environment requires mutual trust.
- Preserve the platform session across provider changes. Preview the transfer and obtain confirmation. Summary is the default. Never forward conversation data silently.

## Engineering

- Verify locally by default. Do not run hosted CI for every task, push, PR, review round or merge. Batch native checks when a milestone, release, explicit request or material platform risk requires evidence unavailable locally. Reuse applicable results, select only missing targets and record what remains unverified. Keep GitHub Actions manual except for automatic version-tag packaging in tag.yml and its RC-only archive publication in publish-rc.yml. Reserve long performance runs for baseline or regression work. See the [CI policy](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md).

- Update `yiwocode-pages` for every release. Follow the [release checklist](https://github.com/yiwocode/yiwocode-docs/blob/main/development/release.md) for announcements, public downloads, Cloudflare Pages verification and rollback. Keep the homepage separate from the embedded Web client.
- Use a cross-platform builder for local development and CI. Keep all generated output, caches and provisioned tools under the source checkout's Git-ignored `build/` directory. Create it on demand. Keep the builder source, manifests, version pins and lockfiles tracked outside it.
- Reuse compatible installed tools read-only. Provision missing or new build dependencies only under `build/`. Never install or upgrade tools globally at system or user level, or modify persistent PATH or shell settings. Scope environment changes to the build process and its children. Report tools that cannot be provisioned locally.
- Use the latest stable Rust toolchain, edition and stable component releases. Pin the tested resolution for repeatable builds. Use the file layout in [coding standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/coding-standards.md). Never add a project-owned `mod.rs`.
- Follow [dependency and disk rules](https://github.com/yiwocode/yiwocode-docs/blob/main/development/storage.md). Never delete shared caches, credentials or user data to reclaim space.
- Measure CPU, memory, latency and disk impact from the first executable using [the performance plan](https://github.com/yiwocode/yiwocode-docs/blob/main/development/performance.md). Separate server costs from agent costs.
- Prefer a failing test before changing core behavior. Run applicable checks, record results and update affected docs and tasks. Do not claim unrun tests or unmeasured performance. Keep proposed design choices separate from accepted requirements.
