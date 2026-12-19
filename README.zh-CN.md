# YiwoCode

[English](README.md) · [文档中心](https://github.com/yiwocode/yiwocode-docs/blob/main/README.md) · [贡献指南](CONTRIBUTING.md)

[项目主页仓库](https://github.com/yiwocode/yiwocode-pages)独立维护官网和版本公告，后续通过 Cloudflare Pages 对外发布。

YiwoCode 是可自托管的多 Agent 编程工作台。Agent 在开发机上执行。用户可以从浏览器创建会话，用 CLI 接续操作，在同一条时间线上查看执行结果、处理审批和审查代码变更。

**工程初始化阶段。** 在产品仓库根目录运行 `python3 -B build.py ci` 可构建并检查服务端库。宿主要求见[贡献指南](CONTRIBUTING.md)。尚无可执行服务或已发布的安装脚本。下文链接中的命令均为计划接口。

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
