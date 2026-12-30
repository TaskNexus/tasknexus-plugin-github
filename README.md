# TaskNexus GitHub Plugin

TaskNexus 官方开源 GitHub 集成插件（`http_worker` 纯 Rust 后端 + React 19 前端），支持 `github.com` 与 GitHub Enterprise Server。

## 核心能力

- **项目级 GitHub 配置**：支持 Base URL（自动适配 `api.github.com` 与 GitHub Enterprise `/api/v3`）、Personal Access Token、OAuth App 与 Scope 配置，内置 Token 连通性测试。
- **个人账号 OAuth 绑定与环境变量注入**：支持多项目维度绑定个人 GitHub 账号，在工作流执行时自动注入 `AUTH_GITHUB_*` 环境变量。
- **仓库参数控件与通用 Git 提供方服务**：提供 `github_project`、`github_repository`、`github_repositories` 参数控件，并通过 `git_provider.github` 服务无缝接入宿主仓库与分支下拉选择。
- **工作流编排组件**：
  - `github_create_tag`：创建轻量或附注标签
  - `github_create_pull_request`：创建 Pull Request 并支持指派、评审人与标签
  - `github_trigger_workflow`：通过 `workflow_dispatch` 触发 GitHub Actions 工作流
  - `github_create_release`：创建 Release / Pre-release
- **5 类 Webhook 工作流触发器（支持 `X-Hub-Signature-256` 验签与自动同步 Repo Webhook）**：
  - `github.push`、`github.pull_request`、`github.tag_push`、`github.workflow_run`、`github.release`
- **MCP 查询工具**：`github_list_branches`、`github_get_commit`、`github_list_pull_requests`、`github_list_releases`。

## 本地开发与验证

```bash
cargo test
cd frontend && npm install && npm run type-check && npm run test && npm run build
```

## License

MIT
