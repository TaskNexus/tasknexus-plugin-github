import { http } from '@tasknexus/plugin-sdk'

export type GitHubProjectConfig = {
  base_url: string
  api_base_url?: string
  client_id: string
  client_secret?: string
  has_client_secret?: boolean
  access_token?: string
  has_access_token?: boolean
  redirect_uri: string
  scopes: string
  configured?: boolean
  clear_client_secret?: boolean
  clear_access_token?: boolean
}

export type GitHubTestTokenResult = {
  ok: boolean
  base_url: string
  api_base_url: string
  repository_count: number
  username?: string
}

export type GitHubProjectBinding = {
  project_id: number
  project_name: string
  configured: boolean
  bound: boolean
  base_url?: string
  github_user_id?: string
  github_username?: string
  github_name?: string
  github_avatar_url?: string
  github_web_url?: string
  scope?: string
  token_type?: string
  expires_at?: string | null
  last_refreshed_at?: string | null
  updated_at?: string | null
}

export const githubKeys = {
  all: ['plugin-github'] as const,
  accounts: () => [...githubKeys.all, 'accounts'] as const,
  status: (projectId: number | null) =>
    [...githubKeys.all, 'status', projectId ?? 'none'] as const,
}

export const githubApi = {
  accounts: () =>
    http
      .get<{ items: GitHubProjectBinding[] }>('/api/auth/github/accounts/')
      .then((response) => response.data.items ?? []),
  status: (projectId: number) =>
    http
      .get<GitHubProjectBinding>('/api/auth/github/status/', {
        params: { project_id: projectId },
      })
      .then((response) => response.data),
  loginUrl: (projectId: number) =>
    http
      .get<{ authorize_url: string; state: string; project_id: number }>(
        '/api/auth/github/login_url/',
        { params: { project_id: projectId } },
      )
      .then((response) => response.data),
  bind: (payload: { code: string; state: string }) =>
    http
      .post<GitHubProjectBinding>('/api/auth/github/bind/', payload)
      .then((response) => response.data),
  unbind: (projectId: number) =>
    http
      .post<{ message: string; project_id: number }>('/api/auth/github/unbind/', {
        project_id: projectId,
      })
      .then((response) => response.data),
  testToken: (
    projectId: number | string,
    payload: { base_url?: string; api_base_url?: string; access_token?: string },
  ) =>
    http
      .post<GitHubTestTokenResult>(`/api/github/projects/${projectId}/test-token/`, payload)
      .then((response) => response.data),
}
