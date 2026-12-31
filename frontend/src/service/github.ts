import { http } from '@tasknexus/plugin-sdk'

export type GitHubAuthMode = 'oauth_app' | 'github_app'

export type GitHubProjectConfig = {
  auth_mode: GitHubAuthMode
  base_url: string
  api_base_url?: string
  client_id: string
  client_secret?: string
  has_client_secret?: boolean
  redirect_uri: string
  scopes: string
  app_id?: string
  installation_id?: string
  app_private_key?: string
  has_app_private_key?: boolean
  github_app_configured?: boolean
  has_project_oauth_token?: boolean
  project_auth_ready?: boolean
  project_oauth_username?: string
  project_oauth_avatar_url?: string
  project_oauth_web_url?: string
  project_oauth_connected_at?: string
  project_oauth_expires_at?: string
  configured?: boolean
  clear_client_secret?: boolean
  clear_app_private_key?: boolean
  clear_project_oauth_token?: boolean
}

export type GitHubTestConnectionResult = {
  ok: boolean
  auth_mode: GitHubAuthMode
  base_url: string
  api_base_url: string
  repository_count: number
  username?: string
  app_name?: string
  installation_id?: string
}

export type GitHubAppInstallation = {
  id: string
  account_login: string
  account_type: string
  account_avatar_url: string
  target_type: string
  repository_selection: string
  html_url: string
}

export type GitHubProjectBinding = {
  purpose?: 'personal' | 'project_connect'
  project_id: number
  project_name: string
  configured?: boolean
  bound?: boolean
  connected?: boolean
  base_url?: string
  username?: string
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
  projectAuthorizeUrl: (projectId: number | string) =>
    http
      .get<{ authorize_url: string; state: string; project_id: number; purpose: string }>(
        `/api/github/projects/${projectId}/oauth/authorize-url/`,
      )
      .then((response) => response.data),
  disconnectProjectOAuth: (projectId: number | string) =>
    http
      .post<{ ok: boolean; project_id: number; message: string }>(
        `/api/github/projects/${projectId}/oauth/disconnect/`,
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
  listAppInstallations: (
    projectId: number | string,
    payload: {
      base_url?: string
      api_base_url?: string
      app_id?: string
      app_private_key?: string
    },
  ) =>
    http
      .post<{ items: GitHubAppInstallation[] }>(
        `/api/github/projects/${projectId}/app/installations/`,
        payload,
      )
      .then((response) => response.data.items ?? []),
  testConnection: (
    projectId: number | string,
    payload: {
      auth_mode?: GitHubAuthMode
      base_url?: string
      api_base_url?: string
      app_id?: string
      installation_id?: string
      app_private_key?: string
    },
  ) =>
    http
      .post<GitHubTestConnectionResult>(
        `/api/github/projects/${projectId}/test-connection/`,
        payload,
      )
      .then((response) => response.data),
}
