import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useSearchParams } from 'react-router'
import {
  confirm,
  errorMessage,
  Field,
  Input,
  pluginKeys,
  pluginsApi,
  SaveBar,
  SegmentedControl,
  SettingsQueryGuard,
  SettingsSection,
  toast,
  type PluginProjectSettingsSectionProps,
} from '@tasknexus/plugin-sdk'
import { GITHUB_OAUTH_STATE_KEY } from '@/features/personal/github-bindings-card'
import {
  githubApi,
  githubKeys,
  type GitHubAppInstallation,
  type GitHubAuthMode,
  type GitHubProjectConfig,
  type GitHubTestConnectionResult,
} from '@/service/github'
import { GitHubAppSection } from './github-app-section'
import { allGithubScopes, DEFAULT_GITHUB_SCOPES, normalizeGithubScopes } from './github-scopes'
import { OAuthAppSection } from './oauth-app-section'

const DEFAULT_BASE_URL = 'https://github.com'

const defaultRedirectUri = () => `${window.location.origin}/auth/github/callback`

function trimTrailingSlashes(value: string): string {
  return value.trim().replace(/\/+$/, '')
}

function formFromConfig(config?: Partial<GitHubProjectConfig> | null) {
  const mode: GitHubAuthMode = config?.auth_mode === 'github_app' ? 'github_app' : 'oauth_app'
  return {
    auth_mode: mode,
    base_url: config?.base_url || DEFAULT_BASE_URL,
    api_base_url: config?.api_base_url ?? '',
    client_id: config?.client_id ?? '',
    redirect_uri: config?.redirect_uri || defaultRedirectUri(),
    scopes: normalizeGithubScopes(
      config?.scopes !== undefined ? config.scopes : DEFAULT_GITHUB_SCOPES,
    ),
    app_id: config?.app_id ?? '',
    installation_id: config?.installation_id ?? '',
  }
}

export function ProjectGitHubSettingsPanel({
  projectId,
  onDirtyChange,
}: PluginProjectSettingsSectionProps) {
  const { t } = useTranslation('githubSettings')
  const queryClient = useQueryClient()
  const [params, setParams] = useSearchParams()
  const handledConnectRef = useRef(false)

  const configQuery = useQuery({
    queryKey: pluginKeys.projectConfig(projectId, 'github'),
    queryFn: () => pluginsApi.getProjectConfig<GitHubProjectConfig>(projectId, 'github'),
    enabled: Boolean(projectId),
  })

  const [form, setForm] = useState(() => formFromConfig(null))
  const [baseline, setBaseline] = useState(() => formFromConfig(null))
  const [clientSecret, setClientSecret] = useState('')
  const [appPrivateKey, setAppPrivateKey] = useState('')
  const [clearAppPrivateKey, setClearAppPrivateKey] = useState(false)
  const [installations, setInstallations] = useState<GitHubAppInstallation[]>([])
  const [testResult, setTestResult] = useState<
    { ok: true; data: GitHubTestConnectionResult } | { ok: false; message: string } | null
  >(null)
  const [initialized, setInitialized] = useState(false)

  useEffect(() => {
    setInitialized(false)
    setClientSecret('')
    setAppPrivateKey('')
    setClearAppPrivateKey(false)
    setInstallations([])
    setTestResult(null)
  }, [projectId])

  useEffect(() => {
    if (params.get('github_project') !== 'connected' || handledConnectRef.current) return
    handledConnectRef.current = true
    toast.success(t('projectConnectedSuccess'))
    void queryClient.invalidateQueries({ queryKey: pluginKeys.projectConfig(projectId, 'github') })
    void queryClient.invalidateQueries({ queryKey: ['params-support'] })
    const next = new URLSearchParams(params)
    next.delete('github_project')
    setParams(next, { replace: true })
  }, [params, setParams, projectId, queryClient, t])

  useEffect(() => {
    if (!configQuery.data || initialized) return
    const next = formFromConfig(configQuery.data.config)
    setForm(next)
    setBaseline(next)
    setInitialized(true)
  }, [configQuery.data, initialized])

  const dirty =
    initialized &&
    (JSON.stringify(form) !== JSON.stringify(baseline) ||
      clientSecret.trim().length > 0 ||
      appPrivateKey.trim().length > 0 ||
      clearAppPrivateKey)

  useEffect(() => {
    onDirtyChange(dirty)
    return () => onDirtyChange(false)
  }, [dirty, onDirtyChange])

  const update = (patch: Partial<typeof form>) =>
    setForm((current) => ({ ...current, ...patch }))

  const toggleScope = (scope: string, checked: boolean) => {
    const selected = new Set(form.scopes)
    if (checked) selected.add(scope)
    else selected.delete(scope)
    update({ scopes: allGithubScopes.filter((item) => selected.has(item)) })
  }

  const saveMutation = useMutation({
    mutationFn: () => {
      const payload: GitHubProjectConfig = {
        auth_mode: form.auth_mode,
        base_url: trimTrailingSlashes(form.base_url || DEFAULT_BASE_URL),
        api_base_url: trimTrailingSlashes(form.api_base_url),
        client_id: form.client_id.trim(),
        redirect_uri: form.redirect_uri.trim(),
        scopes: form.scopes.join(' '),
        client_secret: clientSecret.trim() || configQuery.data?.config?.client_secret || '',
        app_id: form.app_id.trim(),
        installation_id: form.installation_id.trim(),
      }
      if (clearAppPrivateKey) {
        payload.clear_app_private_key = true
      } else if (appPrivateKey.trim()) {
        payload.app_private_key = appPrivateKey.trim()
      }
      return pluginsApi.updateProjectConfig<GitHubProjectConfig>(projectId, 'github', payload)
    },
    onSuccess: (response) => {
      const next = formFromConfig(response.config)
      queryClient.setQueryData(pluginKeys.projectConfig(projectId, 'github'), response)
      void queryClient.invalidateQueries({ queryKey: githubKeys.all })
      void queryClient.invalidateQueries({ queryKey: ['params-support'] })
      setClientSecret('')
      setAppPrivateKey('')
      setClearAppPrivateKey(false)
      setForm(next)
      setBaseline(next)
      toast.success(t('saved'))
    },
    onError: (error) => {
      toast.error(errorMessage(error, t('saveFailed')))
    },
  })

  const authorizeMutation = useMutation({
    mutationFn: () => githubApi.projectAuthorizeUrl(projectId),
    onSuccess: (data) => {
      if (data.state) sessionStorage.setItem(GITHUB_OAUTH_STATE_KEY, data.state)
      window.location.href = data.authorize_url
    },
    onError: (error) => {
      toast.error(errorMessage(error))
    },
  })

  const disconnectMutation = useMutation({
    mutationFn: () => githubApi.disconnectProjectOAuth(projectId),
    onSuccess: () => {
      setTestResult(null)
      void queryClient.invalidateQueries({
        queryKey: pluginKeys.projectConfig(projectId, 'github'),
      })
      void queryClient.invalidateQueries({ queryKey: ['params-support'] })
      toast.success(t('projectDisconnectedSuccess'))
    },
    onError: (error) => {
      toast.error(errorMessage(error))
    },
  })

  const detectInstallationsMutation = useMutation({
    mutationFn: () =>
      githubApi.listAppInstallations(projectId, {
        base_url: trimTrailingSlashes(form.base_url || DEFAULT_BASE_URL),
        api_base_url: trimTrailingSlashes(form.api_base_url),
        app_id: form.app_id.trim(),
        app_private_key: clearAppPrivateKey ? '' : appPrivateKey.trim(),
      }),
    onSuccess: (items) => {
      setInstallations(items)
      if (items.length === 0) {
        toast.error(t('detectInstallationsEmpty'))
      } else if (items.length === 1 && !form.installation_id.trim()) {
        update({ installation_id: items[0].id })
      }
    },
    onError: (error) => {
      toast.error(errorMessage(error))
    },
  })

  const testConnectionMutation = useMutation({
    mutationFn: () =>
      githubApi.testConnection(projectId, {
        auth_mode: form.auth_mode,
        base_url: trimTrailingSlashes(form.base_url || DEFAULT_BASE_URL),
        api_base_url: trimTrailingSlashes(form.api_base_url),
        app_id: form.app_id.trim(),
        installation_id: form.installation_id.trim(),
        app_private_key: clearAppPrivateKey ? '' : appPrivateKey.trim(),
      }),
    onSuccess: (data) => {
      setTestResult({ ok: true, data })
    },
    onError: (error) => {
      setTestResult({ ok: false, message: errorMessage(error, t('testFailedTitle')) })
    },
  })

  const handleDisconnect = async () => {
    const ok = await confirm({
      title: t('disconnectConfirmTitle'),
      description: t('disconnectConfirmDesc'),
      confirmText: t('disconnectConnect'),
    })
    if (ok) disconnectMutation.mutate()
  }

  const handleReset = () => {
    setForm(baseline)
    setClientSecret('')
    setAppPrivateKey('')
    setClearAppPrivateKey(false)
    setTestResult(null)
  }

  const savedConfig = configQuery.data?.config

  return (
    <SettingsQueryGuard
      isLoading={configQuery.isPending}
      isError={configQuery.isError}
      error={configQuery.error}
      errorTitle={t('loadFailed')}
      onRetry={() => void configQuery.refetch()}
    >
      <div className="flex flex-col gap-5">
        <SettingsSection
          icon="icon-[ri--github-line]"
          iconTone="accent"
          title={t('modeTitle')}
          description={t('modeDescription')}
        >
          <SegmentedControl<GitHubAuthMode>
            value={form.auth_mode}
            options={[
              { value: 'oauth_app', label: t('modeOAuthApp') },
              { value: 'github_app', label: t('modeGitHubApp') },
            ]}
            onChange={(nextMode: GitHubAuthMode) => {
              setTestResult(null)
              update({ auth_mode: nextMode })
            }}
          />

          <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
            <Field label="GitHub Base URL" hint={t('baseUrlHint')}>
              <Input
                value={form.base_url}
                placeholder={DEFAULT_BASE_URL}
                onChange={(event: React.ChangeEvent<HTMLInputElement>) => {
                  setTestResult(null)
                  update({ base_url: event.target.value })
                }}
              />
            </Field>
            <Field label={t('apiBaseUrlLabel')} hint={t('apiBaseUrlHint')}>
              <Input
                value={form.api_base_url}
                placeholder="https://api.github.com"
                onChange={(event: React.ChangeEvent<HTMLInputElement>) => {
                  setTestResult(null)
                  update({ api_base_url: event.target.value })
                }}
              />
            </Field>
          </div>
        </SettingsSection>

        {form.auth_mode === 'oauth_app' ? (
          <OAuthAppSection
            clientId={form.client_id}
            clientSecret={clientSecret}
            redirectUri={form.redirect_uri}
            scopes={form.scopes}
            savedConfig={savedConfig}
            dirty={dirty}
            authorizing={authorizeMutation.isPending}
            disconnecting={disconnectMutation.isPending}
            testing={testConnectionMutation.isPending}
            testResult={testResult}
            defaultRedirectUri={defaultRedirectUri()}
            onClientIdChange={(value) => update({ client_id: value })}
            onClientSecretChange={setClientSecret}
            onRedirectUriChange={(value) => update({ redirect_uri: value })}
            onToggleScope={toggleScope}
            onAuthorize={() => authorizeMutation.mutate()}
            onDisconnect={() => void handleDisconnect()}
            onTestConnection={() => testConnectionMutation.mutate()}
          />
        ) : (
          <GitHubAppSection
            appId={form.app_id}
            installationId={form.installation_id}
            privateKey={appPrivateKey}
            clearPrivateKey={clearAppPrivateKey}
            clientId={form.client_id}
            clientSecret={clientSecret}
            redirectUri={form.redirect_uri}
            savedConfig={savedConfig}
            installations={installations}
            detecting={detectInstallationsMutation.isPending}
            testing={testConnectionMutation.isPending}
            testResult={testResult}
            defaultRedirectUri={defaultRedirectUri()}
            onAppIdChange={(value) => {
              setTestResult(null)
              update({ app_id: value })
            }}
            onInstallationIdChange={(value) => {
              setTestResult(null)
              update({ installation_id: value })
            }}
            onPrivateKeyChange={(value) => {
              setAppPrivateKey(value)
              if (clearAppPrivateKey) setClearAppPrivateKey(false)
              setTestResult(null)
            }}
            onClearPrivateKey={() => {
              setAppPrivateKey('')
              setClearAppPrivateKey(true)
              setTestResult(null)
            }}
            onDetectInstallations={() => detectInstallationsMutation.mutate()}
            onTestConnection={() => testConnectionMutation.mutate()}
            onClientIdChange={(value) => update({ client_id: value })}
            onClientSecretChange={setClientSecret}
            onRedirectUriChange={(value) => update({ redirect_uri: value })}
          />
        )}

        <SaveBar
          dirty={dirty}
          loading={saveMutation.isPending}
          label={t('save')}
          disableWhenClean
          onSave={() => saveMutation.mutate()}
          onReset={handleReset}
        />
      </div>
    </SettingsQueryGuard>
  )
}
