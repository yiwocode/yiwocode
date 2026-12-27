# YiwoCode contributor instructions

Manage three independent Git repositories. The root holds the product, `docs/` holds the design and task ledger, and `pages/` holds the public project homepage and release announcements. Check status and remotes separately. Never stage a nested checkout in the parent. See [Contributing](CONTRIBUTING.md) for setup.

Read [the decision index](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md), the relevant ADRs and [the task list](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md) before editing. Follow [the workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md). Keep the change small, preserve unrelated work and report any unverified behavior.

For Rust work, read the [Rust engineering standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/overview.md) and the sections for the affected boundaries before editing. Use the local `docs/development/rust/` directory when available. Keep domain rules independent of frameworks, preserve typed error sources and make authorization, transaction and recovery boundaries explicit.

## Product acceptance

- Prioritize [usable defaults](https://github.com/yiwocode/yiwocode-docs/blob/main/product/everyday-use.md). Verify first use, returning with valid access and recovery from a refusal. Keep routine checks in the background. Require a concrete risk and a new user decision for each interruption. Reject redundant prompts, unrelated setup and dead ends. Preserve server authorization, explicit transfers and required native decisions.
- Read the [product acceptance rules](https://github.com/yiwocode/yiwocode-docs/blob/main/development/product-acceptance.md) and the original user goal before splitting work. Specify the ordinary entry, authorized target, observable effect, failure and recovery. Give every temporary limitation a receiving task, dependency, removal condition and regression. Keep required outcomes in scope.
- Prove each required client independently on the applicable build. Trace from the embedded Web or full-screen TUI to the actual receiver, file, process or authorized state. Keep mock, replay, adapter-only, special-build and CLI automation results separate. Verify the first real path before expanding dependent work.
- For user-facing work, finish the entire implementation and author self-tests before delegating one task-level uncoached trial to an independent tester who did not implement the work or perform its engineering review. Use authorized isolated resources only. Compare real screens and actions with the agreed design. Record the first attempt, failures, recovery, limitations and explicit product decision separately from engineering approval. Require both approvals before delivery. Evaluate prototypes as design only. Document the boundary of internal and documentation tasks without claiming runtime results.

## Independent Agent review

- During development use author self-tests only. After completing the entire task, its checks and any required product trial, follow the [independent review standard](https://github.com/yiwocode/yiwocode-docs/blob/main/development/independent-review.md). For every task, including documentation, tests, tooling and releases, delegate one complete review to a separate Agent with a fresh context who took no part in the changes. Give the reviewer the original requirements, acceptance criteria, repository bases, full diffs including new files and actual test evidence. Reviewers inspect the changes read-only and do not delegate another review of the review itself.
- Follow the [review workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md). Require a separate risk assessment for sensitive work. Report all required findings together with the violated requirement or concrete risk, evidence and closure criteria. Keep optional suggestions separate. The author fixes and retests. Focus independent rechecks on the findings, changed scope and affected regressions. Require explicit approval of the final revision.
- For Rust changes, apply the [review checklist](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/anti-patterns.md) to the actual call paths. Check failure effects and redaction as well as the successful path.
- Record the reviewer, reviewed revisions, findings, verification and explicit approval in the task ledger. Never self-approve, merge or mark a task Done without independent approval of the final changes. If no reviewer is available, record the blocker. Approval grants no permission to commit, push or publish.

## Language

- Use English for identifiers, all code comments including rustdoc and JSDoc, diagnostics written by developers, and all project-authored Git and GitHub records. This includes commits, branches, issues, pull requests, reviews, discussions, workflow annotations and releases.
- Documentation files may use Chinese. Product localization, user content and raw provider output retain their intended languages. Write GitHub summaries of documentation changes in English.

## Boundaries

- P0 ships the independent Rust server, Web client and full Rust CLI. P1 uses Rust with GPUI on desktop, Swift on Apple mobile platforms and Kotlin on Android. Never package the Web client as an app.
- Use native adapters for RPi, Pi, Claude Code, Codex, AGY and Grok. Additional agents use negotiated ACP capabilities. Keep the client protocol independent of both.
- Treat Agent and SDK releases as optional display and test metadata. Never gate discovery, sessions, actions or recovery on a release number or predict compatibility from it. If an Agent rejects a requested feature, explain that failure at the action and keep other work available. Preserve protocol negotiation, target identity, server authorization and required approvals.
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
