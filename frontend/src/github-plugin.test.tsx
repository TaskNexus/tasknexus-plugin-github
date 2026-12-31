import { describe, expect, it } from 'vitest'
import githubPlugin from './index'
import { githubSettingsLocale } from './locales'
import { normalizeGithubScopes } from './features/settings/github-scopes'
import { GITHUB_WORKFLOW_TRIGGERS } from './features/triggers/github-trigger-definitions'

describe('tasknexus-plugin-github', () => {
  it('registers plugin metadata, param controls, triggers, and third-party account', () => {
    expect(githubPlugin.id).toBe('github')
    expect(githubPlugin.paramControls?.map((item) => item.type)).toEqual([
      'github_project',
      'github_repository',
      'github_repositories',
    ])
    expect(githubPlugin.workflowTriggers?.map((item) => item.type)).toEqual([
      'push',
      'pull_request',
      'tag_push',
      'workflow_run',
      'release',
    ])
    expect(githubPlugin.thirdPartyAccounts?.[0]?.key).toBe('github')
    expect(githubPlugin.publicRoutes?.[0]?.path).toBe('auth/github/callback')
  })

  it('exposes dual pure-app authentication mode labels without manual PAT fields', () => {
    expect(githubSettingsLocale.zh.modeOAuthApp).toBe('GitHub OAuth App')
    expect(githubSettingsLocale.zh.modeGitHubApp).toBe('GitHub App')
    expect(githubSettingsLocale.zh.authorizeConnect).toBeTruthy()
    expect(githubSettingsLocale.zh.detectInstallations).toBeTruthy()
  })

  it('normalizes github oauth scopes in canonical order', () => {
    expect(normalizeGithubScopes('user:email repo unknown_scope')).toEqual(['repo', 'user:email'])
  })

  it('validates auto-sync triggers require repository selection', () => {
    const pushTrigger = GITHUB_WORKFLOW_TRIGGERS.find((item) => item.type === 'push')
    expect(pushTrigger).toBeDefined()
    expect(pushTrigger?.validate?.({}, 'auto')).toHaveLength(1)
    expect(pushTrigger?.validate?.({ repository_id: 101 }, 'auto')).toEqual([])
    expect(pushTrigger?.validate?.({}, 'manual')).toEqual([])
  })
})
