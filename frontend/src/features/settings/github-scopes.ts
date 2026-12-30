export const GITHUB_SCOPE_GROUPS: Array<{
  key: string
  scopes: Array<{ value: string; description: string }>
}> = [
  {
    key: 'repo',
    scopes: [
      { value: 'repo', description: '读写公私仓库代码、标签、PR 与 Release' },
      { value: 'public_repo', description: '仅读写公开仓库' },
      { value: 'workflow', description: '触发与更新 GitHub Actions 工作流' },
    ],
  },
  {
    key: 'user',
    scopes: [
      { value: 'read:user', description: '读取个人基础资料' },
      { value: 'user:email', description: '读取主邮箱地址' },
      { value: 'read:org', description: '读取所属组织与团队信息' },
    ],
  },
  {
    key: 'hooks',
    scopes: [
      { value: 'admin:repo_hook', description: '管理仓库 Webhook（自动同步触发器）' },
      { value: 'write:packages', description: '发布 GitHub Packages' },
      { value: 'read:packages', description: '读取 GitHub Packages' },
    ],
  },
]

export const allGithubScopes = GITHUB_SCOPE_GROUPS.flatMap((group) =>
  group.scopes.map((item) => item.value),
)

export const DEFAULT_GITHUB_SCOPES = 'repo read:user user:email workflow admin:repo_hook'

export function normalizeGithubScopes(raw: string | string[] | undefined | null): string[] {
  const parts = Array.isArray(raw)
    ? raw
    : String(raw ?? '')
        .split(/[\s,]+/)
        .map((item) => item.trim())
        .filter(Boolean)
  const allowed = new Set(allGithubScopes)
  const selected = new Set(parts.filter((item) => allowed.has(item)))
  return allGithubScopes.filter((item) => selected.has(item))
}
