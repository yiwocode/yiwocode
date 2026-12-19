# Contributing to YiwoCode

The project and its documentation have separate Git histories. From a fresh checkout of the project, clone the documentation into the ignored `docs/` directory.

```sh
git clone https://github.com/yiwocode/yiwocode-docs.git docs
```

Use `git status` for the project and `git -C docs status` for the documentation. Commit and push changes in each repository separately.

Start with the [decision index](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) and [task list](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md). Choose a small, verifiable change. Record the acceptance criteria, test it, and update the affected documentation with the implementation.

The [build standard](https://github.com/yiwocode/yiwocode-docs/blob/main/development/storage.md) requires a cross-platform builder for development and CI. Use the ignored `build/` directory at the root of the source checkout for build outputs, caches and any missing or additional tools. Keep the bootstrap code and dependency locks in version control. Do not install build dependencies globally or change persistent environment settings. The builder is planned for the workspace initialization milestone.

Use short-lived branches off `main`. Follow Conventional Commits, for example `fix(session): preserve pending messages on reconnect`. Use English for all code comments and all project-authored GitHub records, including titles, descriptions, reviews and release notes. Documentation may be written in Chinese.

In the pull request, explain the user-visible change, reference the task, list checks and platforms tested, and identify risks and unverified cases. Include before-and-after resource measurements when relevant. Never include private prompts, access tokens, local credentials or unredacted traces.

See [workflow](https://github.com/yiwocode/yiwocode-docs/blob/main/development/workflow.md), [coding standards](https://github.com/yiwocode/yiwocode-docs/blob/main/development/coding-standards.md), [disk management](https://github.com/yiwocode/yiwocode-docs/blob/main/development/storage.md) and [performance measurement](https://github.com/yiwocode/yiwocode-docs/blob/main/development/performance.md).
