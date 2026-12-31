# TaskNexus GitHub Plugin

TaskNexus 官方开源 GitHub 集成插件（`http_worker` 纯 Rust 后端 + React 19 前端），采用**纯 App 认证架构**（无需手动管理 Personal Access Token），支持 `github.com` 与 GitHub Enterprise Server。

## 核心能力

- **纯 App 双认证模式**：
  - **GitHub OAuth App 模式**：配置 `Client ID` / `Client Secret` / `Redirect URI` 后一键授权连接项目，自动加密存储项目级 OAuth 令牌，并复用同一应用支持成员个人账号绑定。
  - **GitHub App 模式**：配置 `App ID`、`PEM 私钥` 与 `Installation ID`（内置一键自动检测已安装组织/账号），后端使用 RS256 自动签发短效 JWT 换取并缓存 Installation Token（自动续期、脱离个人账号、细粒度仓库权限）。
- **个人账号 OAuth 绑定与环境变量注入**：支持多项目维度绑定个人 GitHub 账号，在工作流执行时自动注入 `AUTH_GITHUB_*` 环境变量。
- **仓库参数控件与通用 Git 提供方服务**：提供 `github_project`、`github_repository`、`github_repositories` 参数控件，并通过 `git_provider.github` 服务无缝接入宿主仓库与分支下拉选择。
- **4 个工作流编排组件**：`github_create_tag`、`github_create_pull_request`、`github_trigger_workflow`、`github_create_release`。
- **5 类 Webhook 工作流触发器（支持 `X-Hub-Signature-256` 验签与自动同步 Repo Webhook）**：`github.push`、`github.pull_request`、`github.tag_push`、`github.workflow_run`、`github.release`。
- **4 个 MCP 查询工具**：`github_list_branches`、`github_get_commit`、`github_list_pull_requests`、`github_list_releases`。

## 本地开发与验证

```bash
cargo test
cd frontend && npm install && npm run type-check && npm run test && npm run build
```

## License

MIT
