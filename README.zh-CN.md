# YiwoCode

[English](README.md) · [文档中心](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) · [贡献指南](CONTRIBUTING.md)

YiwoCode 的主域名为 `yiwocode.com`。[官网](https://yiwocode.com/)由 Cloudflare Pages 从 GitHub 上独立的[主页仓库](https://github.com/yiwocode/yiwocode-pages)发布。

YiwoCode 是可自托管的多 Agent 编程工作台。Agent 在开发机上执行。用户可以从浏览器创建会话，用 CLI 接续操作，在同一条时间线上查看执行结果、处理审批和审查代码变更。

**本机开发预览。** 运行 `python3 -B build.py build`，将构建器显示的宿主三元组代入 `build/target/<host>/debug/yiwocoded` 并启动（Windows 使用 `yiwocoded.exe`）。默认健康检查地址为 `GET http://127.0.0.1:8443/api/v1/health`。按 Ctrl+C 退出。参阅[开发环境](CONTRIBUTING.md)和[配置说明](https://github.com/yiwocode/yiwocode-docs/blob/main/operations/configuration.md)。停服后以数据目录所有者在终端运行同目录下的 `yiwo admin init`，为首个管理员设置密码。如需离线恢复该账号，运行 `yiwo admin recover`。恢复会撤销该账号的所有登录，原已绑定因子的账号须重新登记。维护和启动须使用相同的 `--data-dir`，详见[本机初始化与升级注意事项](https://github.com/yiwocode/yiwocode-docs/blob/main/security/authentication.md)。回环 [HTTP 接口](https://github.com/yiwocode/yiwocode-docs/blob/main/protocol/http.md)支持密码登录、认证后查询服务身份和退出。仅在可信开发主机使用。完成多因素认证、更改临时密码和刷新凭据仍须通过服务端库。

## 首版

- Rust 常驻服务、内嵌 Web 静态资源、独立 Rust CLI。
- 原生适配 RPi、Pi、Claude Code、Codex、AGY 和 Grok。其他 Agent 经 ACP 使用协商成功的通用能力。
- 支持并行会话、跨 Provider 上下文交接、断线续传和审批。
- 查看文件、Git Diff、提交和独立 Worktree。Worktree 只分开工作目录。
- Linux x86_64 与 ARM64、macOS Apple Silicon、Windows x64。原生桌面和移动端列入后续版本。

## 使用边界

每台服务独立管理账号和设备。具有执行权限的成员共享宿主机环境，须彼此信任。默认只监听回环地址。通过[公网部署验收](https://github.com/yiwocode/yiwocode-docs/blob/main/operations/deployment.md)前不要公开端口。保护源码、提示词和原生账号凭证。

按顺序阅读[产品需求](https://github.com/yiwocode/yiwocode-docs/blob/main/product/prd.md)、[架构](https://github.com/yiwocode/yiwocode-docs/blob/main/architecture/overview.md)、[协议](https://github.com/yiwocode/yiwocode-docs/blob/main/protocol/overview.md)、[适配证据](https://github.com/yiwocode/yiwocode-docs/blob/main/providers/compatibility.md)和[里程碑](https://github.com/yiwocode/yiwocode-docs/blob/main/development/tasks.md)。

按 [Apache-2.0](LICENSE) 开源。第三方 Agent 单独安装。
