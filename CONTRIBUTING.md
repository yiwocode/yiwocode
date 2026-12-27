# Contributing to YiwoCode

The product, documentation and project homepage have independent Git histories. From a fresh product checkout, clone the other repositories into the ignored directories below.

```sh
git clone https://github.com/yiwocode/yiwocode-docs.git docs
git clone https://github.com/yiwocode/yiwocode-pages.git pages
```

| Checkout | Scope | Status |
| --- | --- | --- |
| `.` | Server, embedded Web client and Rust CLI | `git status` |
| `docs/` | Product decisions, specifications and delivery plan | `git -C docs status` |
| `pages/` | Project homepage, installation guidance and release announcements | `git -C pages status` |

Review, commit and push each repository separately. For every product release, update the homepage repository and verify the public announcement and downloads through Cloudflare Pages. Follow the [release checklist](https://github.com/yiwocode/yiwocode-docs/blob/main/development/release.md).

Start with the [decision index](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) and [task list](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md). Choose a small, verifiable change. Record the acceptance criteria, test it, and update the affected documentation with the implementation.

The [build standard](https://github.com/yiwocode/yiwocode-docs/blob/main/development/storage.md) requires a cross-platform builder for development and CI. Use the ignored `build/` directory at the root of the source checkout for build outputs, caches and any missing or additional tools. Keep the bootstrap code and dependency locks in version control. Do not install build dependencies globally or change persistent environment settings.

## Rust design and review

Use the [Rust engineering standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/overview.md) to choose the module boundary and dependencies. Wire concrete adapters at the entry point and keep domain rules free of transport and storage types. Follow [Error and Result](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/error-handling.md) for typed failures, source preservation and public projections. Describe who owns each transaction, what happens on cancellation and which effects may already have occurred.

Use the [Rust review checklist](https://github.com/yiwocode/yiwocode-docs/blob/main/development/rust/anti-patterns.md) when preparing or reviewing a change. Provide evidence for both the intended outcome and the absence of unauthorized effects on failure. Directory and type examples do not require new crates or unrelated rewrites.

## Build and check

Use a trusted Git checkout, Python 3.9+ with TLS and LZMA support, and the host linker and SDK (Linux glibc development files and `cc`, Apple Command Line Tools, or MSVC x64 with the Windows SDK). Git, Python and the host SDK are prerequisites. The builder does not install them. On Windows use `python` if that is the Python 3 command. Server process tests use Python's `sqlite3` module with SQLite 3.37+ to read STRICT tables. The server bundles its own SQLite.

```sh
python3 -B build.py build
python3 -B build.py check
python3 -B build.py package
python3 -B build.py ci --provision
```

The last command runs all steps and a no-change rebuild using project-local tools. Omit `--provision` to allow read-only reuse of matching tools. The first run needs HTTPS access to Rust and GitHub. Checks refresh RustSec advisories and the crates.io index. See [tool pins](tools/versions.json) and [setup](https://github.com/yiwocode/yiwocode-docs/blob/main/development/setup.md). Inspect `build/reports/disk.jsonl` for costs. For `package` or `ci`, use a clean checkout or stage the exact source under review. The builder identifies the indexed Git tree and rejects unstaged or untracked inputs. Find two unsigned archives and their digest inventory under `build/dist/<host>/<version>/<tree>/`. An existing candidate must match exactly. Only use signed, independently verified manifests for installation. The local service executable is under `build/target/<host>/debug/` after `build` and `build/target/<host>/release/` after `package` or `ci`.

For an authorized, offline RC rehearsal use `python3 -B build.py sign-test --release-version VERSION --product-commit FULL_COMMIT --inventory-sha256 REVIEWED_SHA256`. Obtain the approved SHA-256 of `packages.json` separately from the archives. This uses an existing trusted OpenSSL 3 or newer with Ed25519 support and a fresh disposable test signer. Use a private checkout and trusted PATH. It does not issue production keys, launch artifacts or retain a release. See [independent verification](https://github.com/yiwocode/yiwocode-docs/blob/main/development/release.md).

For a local test installation without startup use `python3 -B -m tools.install --help` from a trusted checkout and follow the [offline RC instructions](https://github.com/yiwocode/yiwocode-docs/blob/main/operations/deployment.md). Use an isolated private account, pinned test trust and previously downloaded test files. This manual path only installs program files. Stop the service before removing its version.

Exercise the offline upgrade transaction with `python3 -B -m unittest tools.test_upgrade -v` after initializing the local build directory. The [upgrade rehearsal](https://github.com/yiwocode/yiwocode-docs/blob/main/development/release.md) uses private manual installations and disposable data. Do not use it to switch a live service or automatically roll back user data.

Run `python3 -B build.py web` for the locked React build, formatting, type, lint, Vitest and Playwright checks. The shared builder embeds Web assets in the server. Both check and local CI include the Web gates and run the embedded client against disposable services. A direct Cargo build without the builder serves only the API. All builder tasks need Node.js and pnpm, provisioned from Node.js and npm on first use. Web tests additionally need the pinned Playwright browser download and a host capable of running headless Chromium. Keep the [tool pins](tools/web-pins.json), manifests and pnpm lock under version control. Install only through the builder. Use `build/web/dist/` after a successful run. The Web package version must match the Rust server version. The builder records the version, byte counts and SHA-256 digests in `inventory.txt`. The Rust build checks the three public files before embedding them. Keep the inventory, source maps and local configuration out of served assets. A mismatch requires a clean rebuild from the matching sources. For clean, warm and lock drift integration tests use `python3 -B -m tools.test_web -v` with network access.

For the [server baseline](https://github.com/yiwocode/yiwocode-docs/blob/main/development/performance.md), run `python3 -B build.py perf --provision` on a quiet host. Allow about 53 minutes after compilation. Both `ci` (short smoke only) and `perf` use a pinned psutil wheel from PyPI with standard CPython. They write separate reports under `build/reports/perf/`. Reserve the long workflow for new baselines or targeted regression checks.

## Hosted checks

Validate locally first and reuse relevant results across related tasks. Pushes, PRs and merges do not start GitHub Actions. When a milestone, release, platform risk or explicit request calls for hosted evidence, batch the changes and dispatch **Workspace checks** or **Server idle baseline** on the intended revision. Select the missing platform. The default is Linux x64. Select `all` only for a required four-platform matrix. Record the revision, coverage and outstanding gaps in the task ledger. See the [workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md).

When the Windows x64 source path contains non-ASCII characters, the builder lets the locked `aws-lc-sys` crate use its included Windows objects. Some NASM executables lose Unicode paths. For Cargo children only, the builder omits PATH directories containing `nasm.exe` and empty entries. Keep unrelated build tools on separate PATH entries. An inherited `AWS_LC_SYS_PREBUILT_NASM` or its target-specific equivalent disables this PATH change. The builder leaves Cargo configuration overrides intact. If your policy excludes bundled objects, use an ASCII checkout with a compatible assembler.

For an authorized RC exercise on the public product repository, select **Workspace checks**, branch `main`, **candidate** and the requested targets. This option builds a clean locked release pair with `build.py package --provision` and runs the rehearsal in place. The default dispatch still runs the regular workspace checks. The candidate job requires OpenSSL 3 and publishes no files. Its temporary test key and locally computed inventory digest only check the install pipeline. Release approval and trust must be established independently.

On a trusted Linux or macOS checkout with a matching local build, use `python3 -B -m tools.native offline` to test repeated opt-out installation, rejection, loopback health and data-preserving removal. Run `python3 -B -m unittest tools.test_native` for the manager fixtures. The hosted job also runs `managed` and `clients`. It temporarily registers a random per-user systemd unit with linger, a LaunchAgent or a limited scheduled login task. On Windows it restricts the test directory to the current account. Use only disposable hosted jobs. Normal cleanup stops the test service, removes its registration and reverses any temporary linger setting. If interrupted, discard the runner and its test state. Revert the workflow and tools to withdraw the exercise.

Record the exact job, commit, inventory and suite counts including skips. Treat failed steps, missing managers and skipped checks as gaps. A programmatic start cannot establish login behavior. Check real relogin, unattended operation, cross-package upgrades, recovery, native provider availability and platform-specific terminal coverage separately before release.


To run the local service in an isolated test directory on Linux x86_64, use the following command after building. The ready event reports the loopback port assigned by the OS. Query `GET /api/v1/health` on that address, then press Ctrl+C to release the directory lock. Only use a private directory on a trusted local filesystem.

```sh
build/target/x86_64-unknown-linux-gnu/debug/yiwocoded --listen 127.0.0.1:0 --data-dir build/tmp/demo
```

Use short-lived branches off `main`. Follow Conventional Commits, for example `fix(session): preserve pending messages on reconnect`. Use English for all code comments and all project-authored GitHub records, including titles, descriptions, reviews and release notes. Documentation may be written in Chinese.

In the pull request, explain the user-visible change, reference the task, list checks and platforms tested, and identify risks and unverified cases. Include before-and-after resource measurements when relevant. Never include private prompts, access tokens, local credentials or unredacted traces.

## Proving a user outcome

Start with the [task template](https://github.com/yiwocode/yiwocode-docs/blob/main/development/task-template.md) and the [product acceptance rules](https://github.com/yiwocode/yiwocode-docs/blob/main/development/product-acceptance.md). Identify the user, ordinary entry, target and result. For example, when testing file context, choose two files with the same name and different markers, remove a third and verify the exact contents delivered to the selected agent. An upload receipt proves only the service accepted a file.

1. Test each required client from its own clean state, then test continuity. Keep full-screen keyboard use separate from scripted CLI checks. Record build identity, real effects, denial, cancellation and recovery. Link temporary restrictions to a downstream task with a removal test. Fix any missing result required by this task.
2. After all development and self-tests, arrange one independent product trial for user-facing tasks before engineering review. Record each required client and outcome separately. Give the tester the outcome and authorized environment without an author walkthrough. Record first attempts and compare screens, focus, detours and recovery against the agreed interaction. Keep design, fixture and ordinary-build evidence distinct.
3. Include both decisions in the linked review log when applicable. From the documentation checkout, run `python3 -B development/check_tasks.py --trace J2` for the file journey and `python3 -B development/check_tasks.py --evidence T-M5-108` once its trial is recorded. Structural checks cannot verify the observation or grant approval.

### Keep normal use simple

Try a small local edit with the ordinary defaults, then reopen with valid access. Follow the [everyday use criteria](https://github.com/yiwocode/yiwocode-docs/blob/main/product/everyday-use.md). For every new restriction, show the specific risk, the least disruptive effective response and the recovery path. Count application prompts separately from native approvals. Verify an authorized action succeeds directly, an unauthorized action is rejected and correcting an input lets work continue. Keep these observations in the existing trial.

## Independent Agent review

Every task in all three repositories requires independent Agent review before merge and before completion. This includes changes by humans, documentation-only work and releases. Self-review and passing CI alone do not qualify.

1. Use author self-tests throughout implementation. Once the entire task, its checks and any required product trial are complete, request [one full task review](https://github.com/yiwocode/yiwocode-docs/blob/main/development/independent-review.md). Give a separate Agent with a fresh context the original requirements, acceptance criteria, each repository's base and proposed changes including new files, and sanitized evidence.
2. The reviewer must have had no part in authoring the changes. They inspect the actual diff and supporting files, verify the evidence and report findings without editing the work. Security, authentication, authorization, data migration and external execution require an additional focused assessment.
3. Report all findings together. Tie required fixes to a criterion or concrete risk, evidence and a closure test. Keep suggestions non-blocking. The author addresses findings and reruns affected checks. Focus independent rechecks on open findings and affected changes. Obtain a decision on the final revision.
4. Record the decision and evidence in the [task ledger](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md). Only an explicit `Approved` covering every affected repository permits merge. Mark the task Done after the required merges and acceptance checks. If review is unavailable, record the blocker.

See [workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md), [coding standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/coding-standards.md), [disk management](https://github.com/yiwocode/yiwocode-docs/blob/main/development/storage.md) and [performance measurement](https://github.com/yiwocode/yiwocode-docs/blob/main/development/performance.md).

## Tagged downloads

Creating a new `vX.Y.Z` or `vX.Y.Z-rc.N` tag on the official repository triggers **Tagged packages**. Use a reviewed source commit whose Rust workspace and Web versions both match the tag, without its leading v. Branch pushes, pull requests and tag deletions do not build these packages. Each runner checks the source and inventory. RC builds also exercise the disposable offline installer. In Actions, select the run and download one versioned file per platform for 30 days. Linux and Apple Silicon use tar.gz, Windows uses ZIP. Each contains both executables, licenses and inventory.json in a versioned directory. The builder retains the separate intermediate ZIPs for offline checks. The build jobs have read-only repository access.

After a successful RC tag build, **Publish RC archives** runs from main with Actions read and contents write access. Use a reviewed main commit and a lightweight tag. The job checks the tag, source, four jobs and exact raw artifacts before creating a draft, comparing the uploaded bytes and publishing a prerelease without changing Latest. Retain matching archives and stop on conflicts. The only replacement exception is the approved T-M4-093 refresh of v0.1.0-rc.1. Verify the original release ID, body and four old asset IDs and hashes. Pin the successful package run and its reviewed tag commit. The publisher repair may reattach only the matching detached draft before any asset changes. Freeze main and the tag through reconciliation. Retagging returned this release to draft. Only the publication job can replace the original archives, verify the complete draft and restore prerelease visibility. After interruption inspect the partial set and dispatch the same run ID on main. Refresh signed website metadata and independently verify downloads before permitting installation. The manual Windows service workflow uses an isolated hosted runner and a temporary service identity.

Keep only platform archives on GitHub Releases. Publish installers, the signed inventory, signature and public key on the versioned website after separate review. Stable releases still require independent approval and separate authorization. Do not use unsigned CI downloads as installation trust.
