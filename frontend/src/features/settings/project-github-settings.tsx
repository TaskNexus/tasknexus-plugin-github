import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  Badge,
  Button,
  Checkbox,
  ConnectionTestBar,
  errorMessage,
  Field,
  Input,
  pluginKeys,
  pluginsApi,
  SaveBar,
  SecretField,
  SettingsQueryGuard,
  SettingsSection,
  toast,
  type PluginProjectSettingsSectionProps,
} from '@tasknexus/plugin-sdk'
import {
  githubApi,
  githubKeys,
  type GitHubProjectConfig,
  type GitHubTestTokenResult,
} from '@/service/github'
import {
  allGithubScopes,
  DEFAULT_GITHUB_SCOPES,
  GITHUB_SCOPE_GROUPS,
  normalizeGithubScopes,
} from './github-scopes'

const DEFAULT_BASE_URL = 'https://github.com'

const defaultRedirectUri = () => `${window.location.origin}/auth/github/callback`

function trimTrailingSlashes(value: string): string {
  return value.trim().replace(/\/+$/, '')
}

function formFromConfig(config?: Partial<GitHubProjectConfig> | null) {
  return {
    base_url: config?.base_url || DEFAULT_BASE_URL,
    api_base_url: config?.api_base_url ?? '',
    client_id: config?.client_id ?? '',
    redirect_uri: config?.redirect_uri || defaultRedirectUri(),
    scopes: normalizeGithubScopes(
      config?.scopes !== undefined ? config.scopes : DEFAULT_GITHUB_SCOPES,
    ),
  }
}

export function ProjectGitHubSettingsPanel({
  projectId,
  onDirtyChange,
}: PluginProjectSettingsSectionProps) {
  const { t } = useTranslation('githubSettings')
  const queryClient = useQueryClient()
  const configQuery = useQuery({
    queryKey: pluginKeys.projectConfig(projectId, 'github'),
    queryFn: () => pluginsApi.getProjectConfig<GitHubProjectConfig>(projectId, 'github'),
    enabled: Boolean(projectId),
  })

  const [form, setForm] = useState(() => formFromConfig(null))
  const [baseline, setBaseline] = useState(() => formFromConfig(null))
  const [clientSecret, setClientSecret] = useState('')
  const [accessToken, setAccessToken] = useState('')
  const [clearAccessToken, setClearAccessToken] = useState(false)
  const [testResult, setTestResult] = useState<
    { ok: true; data: GitHubTestTokenResult } | { ok: false; message: string } | null
  >(null)
  const [initialized, setInitialized] = useState(false)

  useEffect(() => {
    setInitialized(false)
    setClientSecret('')
    setAccessToken('')
    setClearAccessToken(false)
    setTestResult(null)
  }, [projectId])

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
      accessToken.trim().length > 0 ||
      clearAccessToken)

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
        base_url: trimTrailingSlashes(form.base_url || DEFAULT_BASE_URL),
        api_base_url: trimTrailingSlashes(form.api_base_url),
        client_id: form.client_id.trim(),
        redirect_uri: form.redirect_uri.trim(),
        scopes: form.scopes.join(' '),
        client_secret: clientSecret.trim() || configQuery.data?.config?.client_secret || '',
      }
      if (clearAccessToken) {
        payload.clear_access_token = true
      } else if (accessToken.trim()) {
        payload.access_token = accessToken.trim()
      }
      return pluginsApi.updateProjectConfig<GitHubProjectConfig>(projectId, 'github', payload)
    },
    onSuccess: (response) => {
      const next = formFromConfig(response.config)
      queryClient.setQueryData(pluginKeys.projectConfig(projectId, 'github'), response)
      void queryClient.invalidateQueries({ queryKey: githubKeys.all })
      void queryClient.invalidateQueries({ queryKey: ['params-support'] })
      setClientSecret('')
      setAccessToken('')
      setClearAccessToken(false)
      setForm(next)
      setBaseline(next)
      toast.success(t('saved'))
    },
    onError: (error) => {
      toast.error(errorMessage(error, t('saveFailed')))
    },
  })

  const testTokenMutation = useMutation({
    mutationFn: () =>
      githubApi.testToken(projectId, {
        base_url: trimTrailingSlashes(form.base_url || DEFAULT_BASE_URL),
        api_base_url: trimTrailingSlashes(form.api_base_url),
        access_token: clearAccessToken ? '' : accessToken.trim(),
      }),
    onSuccess: (data) => {
      setTestResult({ ok: true, data })
    },
    onError: (error) => {
      setTestResult({ ok: false, message: errorMessage(error, t('testTokenFailedTitle')) })
    },
  })

  const savedConfig = configQuery.data?.config
  const maskedSecret = savedConfig?.client_secret ?? ''
  const maskedAccessToken = savedConfig?.access_token ?? ''
  const hasSavedAccessToken = Boolean(savedConfig?.has_access_token || maskedAccessToken)
  const canTestToken = Boolean(accessToken.trim() || (hasSavedAccessToken && !clearAccessToken))

  const handleReset = () => {
    setForm(baseline)
    setClientSecret('')
    setAccessToken('')
    setClearAccessToken(false)
    setTestResult(null)
  }

  return (
    <SettingsQueryGuard
      isLoading={configQuery.isPending}
      isError={configQuery.isError}
      error={configQuery.error}
      errorTitle={t('loadFailed')}
      onRetry={() => void configQuery.refetch()}
    >
      <div className="flex flex-col gap-5">
        <div className="grid grid-cols-1 items-start gap-5 xl:grid-cols-2">
          <SettingsSection
            icon="icon-[ri--github-line]"
            iconTone="accent"
            title={t('instanceTitle')}
            description={t('instanceDescription')}
          >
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

            <SecretField
              label={t('accessTokenLabel')}
              value={accessToken}
              masked={clearAccessToken ? '' : maskedAccessToken}
              configured={!clearAccessToken && hasSavedAccessToken}
              hint={clearAccessToken ? t('accessTokenClearedHint') : undefined}
              placeholder={
                clearAccessToken || !hasSavedAccessToken ? t('accessTokenPlaceholder') : undefined
              }
              clearLabel={t('clearAccessToken')}
              onClear={
                hasSavedAccessToken && !clearAccessToken
                  ? () => {
                      setAccessToken('')
                      setClearAccessToken(true)
                      setTestResult(null)
                    }
                  : undefined
              }
              onChange={(value: string) => {
                setAccessToken(value)
                if (clearAccessToken) setClearAccessToken(false)
                setTestResult(null)
              }}
            />

            <ConnectionTestBar
              status={testResult ? (testResult.ok ? 'success' : 'error') : 'idle'}
              title={
                testResult
                  ? testResult.ok
                    ? t('testTokenSuccessTitle')
                    : t('testTokenFailedTitle')
                  : t('testTokenIdleTitle')
              }
              description={
                testResult
                  ? testResult.ok
                    ? t('testTokenSuccessDetail', {
                        baseUrl: testResult.data.base_url,
                        count: testResult.data.repository_count,
                        user: testResult.data.username
                          ? t('testTokenUserSuffix', { username: testResult.data.username })
                          : '',
                      })
                    : testResult.message
                  : t('testTokenIdleDescription')
              }
              badge={
                testResult?.ok
                  ? t('testTokenRepoBadge', { count: testResult.data.repository_count })
                  : undefined
              }
              actionLabel={t('testToken')}
              loading={testTokenMutation.isPending}
              disabled={!canTestToken}
              onTest={() => testTokenMutation.mutate()}
            />
          </SettingsSection>

          <SettingsSection
            icon="icon-[ri--shield-keyhole-line]"
            iconTone="neutral"
            title={t('oauthTitle')}
            description={t('oauthDescription')}
            badge={
              <Badge size="small" tone={savedConfig?.configured ? 'green' : 'gray'}>
                {savedConfig?.configured
                  ? t('oauthStatusConfigured')
                  : t('oauthStatusIncomplete')}
              </Badge>
            }
          >
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <Field label={t('clientIdLabel')}>
                <Input
                  value={form.client_id}
                  placeholder={t('clientIdPlaceholder')}
                  onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
                    update({ client_id: event.target.value })
                  }
                />
              </Field>
              <SecretField
                label={t('clientSecretLabel')}
                value={clientSecret}
                masked={maskedSecret}
                configured={Boolean(savedConfig?.has_client_secret || maskedSecret)}
                placeholder={t('clientSecretPlaceholder')}
                onChange={setClientSecret}
              />
            </div>

            <Field
              label={t('redirectUriLabel')}
              hint={t('redirectUriHint')}
              action={
                <Button
                  size="small"
                  variant="ghost-accent"
                  onClick={() => update({ redirect_uri: defaultRedirectUri() })}
                >
                  {t('reset')}
                </Button>
              }
            >
              <Input
                value={form.redirect_uri}
                placeholder={defaultRedirectUri()}
                onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
                  update({ redirect_uri: event.target.value })
                }
              />
            </Field>

            <Field label={t('scopesLabel')} hint={t('scopesHint')}>
              <div className="grid grid-cols-1 gap-2 rounded-lg border-[0.5px] border-divider-subtle bg-background-section/40 p-3 sm:grid-cols-2">
                {GITHUB_SCOPE_GROUPS.flatMap((group) => group.scopes).map((scopeItem) => (
                  <Checkbox
                    key={scopeItem.value}
                    checked={form.scopes.includes(scopeItem.value)}
                    label={`${scopeItem.value} — ${scopeItem.description}`}
                    onChange={(checked: boolean) => toggleScope(scopeItem.value, checked)}
                  />
                ))}
              </div>
            </Field>
          </SettingsSection>
        </div>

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
