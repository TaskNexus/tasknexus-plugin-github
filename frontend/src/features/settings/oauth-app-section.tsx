import { useTranslation } from 'react-i18next'
import {
  Alert,
  Avatar,
  Badge,
  Button,
  Checkbox,
  ConnectionTestBar,
  Field,
  formatDateTime,
  Input,
  SecretField,
  SettingsSection,
} from '@tasknexus/plugin-sdk'
import type { GitHubProjectConfig, GitHubTestConnectionResult } from '@/service/github'
import { GITHUB_SCOPE_GROUPS } from './github-scopes'

type OAuthAppSectionProps = {
  clientId: string
  clientSecret: string
  redirectUri: string
  scopes: string[]
  savedConfig?: Partial<GitHubProjectConfig> | null
  dirty: boolean
  authorizing: boolean
  disconnecting: boolean
  testing: boolean
  testResult:
    | { ok: true; data: GitHubTestConnectionResult }
    | { ok: false; message: string }
    | null
  defaultRedirectUri: string
  onClientIdChange: (value: string) => void
  onClientSecretChange: (value: string) => void
  onRedirectUriChange: (value: string) => void
  onToggleScope: (scope: string, checked: boolean) => void
  onAuthorize: () => void
  onDisconnect: () => void
  onTestConnection: () => void
}

export function OAuthAppSection({
  clientId,
  clientSecret,
  redirectUri,
  scopes,
  savedConfig,
  dirty,
  authorizing,
  disconnecting,
  testing,
  testResult,
  defaultRedirectUri,
  onClientIdChange,
  onClientSecretChange,
  onRedirectUriChange,
  onToggleScope,
  onAuthorize,
  onDisconnect,
  onTestConnection,
}: OAuthAppSectionProps) {
  const { t } = useTranslation('githubSettings')
  const maskedSecret = savedConfig?.client_secret ?? ''
  const hasSavedSecret = Boolean(savedConfig?.has_client_secret || maskedSecret)
  const oauthAppComplete = Boolean(savedConfig?.configured)
  const connected = Boolean(savedConfig?.has_project_oauth_token)
  const username = savedConfig?.project_oauth_username || ''

  const badgeTone = connected ? 'green' : oauthAppComplete ? 'orange' : 'gray'
  const badgeText = connected
    ? t('oauthStatusConnected')
    : oauthAppComplete
      ? t('oauthStatusUnconnected')
      : t('oauthStatusIncomplete')

  return (
    <SettingsSection
      icon="icon-[ri--shield-keyhole-line]"
      iconTone="accent"
      title={t('oauthTitle')}
      description={t('oauthDescription')}
      badge={
        <Badge size="small" tone={badgeTone}>
          {badgeText}
        </Badge>
      }
    >
      <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
        <Field label={t('clientIdLabel')}>
          <Input
            value={clientId}
            placeholder={t('clientIdPlaceholder')}
            onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
              onClientIdChange(event.target.value)
            }
          />
        </Field>
        <SecretField
          label={t('clientSecretLabel')}
          value={clientSecret}
          masked={maskedSecret}
          configured={hasSavedSecret}
          placeholder={t('clientSecretPlaceholder')}
          onChange={onClientSecretChange}
        />
      </div>

      <Field
        label={t('redirectUriLabel')}
        hint={t('redirectUriHint')}
        action={
          <Button
            size="small"
            variant="ghost-accent"
            onClick={() => onRedirectUriChange(defaultRedirectUri)}
          >
            {t('useCurrentCallback')}
          </Button>
        }
      >
        <Input
          value={redirectUri}
          placeholder={defaultRedirectUri}
          onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
            onRedirectUriChange(event.target.value)
          }
        />
      </Field>

      <Field label={t('scopesLabel')} hint={t('scopesHint')}>
        <div className="grid grid-cols-1 gap-2 rounded-lg border-[0.5px] border-divider-subtle bg-background-section/40 p-3 sm:grid-cols-2">
          {GITHUB_SCOPE_GROUPS.flatMap((group) => group.scopes).map((scopeItem) => (
            <Checkbox
              key={scopeItem.value}
              checked={scopes.includes(scopeItem.value)}
              label={`${scopeItem.value} — ${scopeItem.description}`}
              onChange={(checked: boolean) => onToggleScope(scopeItem.value, checked)}
            />
          ))}
        </div>
      </Field>

      <div className="flex flex-col gap-3 rounded-xl border-[0.5px] border-divider-subtle bg-background-section/50 p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            {connected && (
              <Avatar
                name={username || 'GH'}
                src={savedConfig?.project_oauth_avatar_url}
                size={32}
                className="size-9"
              />
            )}
            <div className="min-w-0">
              <div className="text-text-primary system-sm-semibold">{t('projectOAuthTitle')}</div>
              <div className="text-text-tertiary system-xs-regular">
                {connected
                  ? t('projectOAuthConnectedHint', { username: username || 'GitHub' })
                  : t('projectOAuthUnconnectedHint')}
              </div>
              {connected && savedConfig?.project_oauth_connected_at && (
                <div className="text-text-quaternary system-xs-regular">
                  {formatDateTime(savedConfig.project_oauth_connected_at)}
                </div>
              )}
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {connected && (
              <Button
                size="small"
                tone="destructive"
                disabled={disconnecting || authorizing}
                loading={disconnecting}
                onClick={onDisconnect}
              >
                {t('disconnectConnect')}
              </Button>
            )}
            <Button
              size="small"
              variant="primary"
              disabled={!oauthAppComplete || dirty || authorizing || disconnecting}
              loading={authorizing}
              onClick={onAuthorize}
            >
              <span className="icon-[ri--github-line] size-4" />
              {connected ? t('reauthorizeConnect') : t('authorizeConnect')}
            </Button>
          </div>
        </div>

        {dirty && (
          <Alert tone="warning">{t('projectOAuthSaveFirstHint')}</Alert>
        )}
      </div>

      <ConnectionTestBar
        status={testResult ? (testResult.ok ? 'success' : 'error') : 'idle'}
        title={
          testResult
            ? testResult.ok
              ? t('testSuccessTitle')
              : t('testFailedTitle')
            : t('testIdleTitle')
        }
        description={
          testResult
            ? testResult.ok
              ? t('testOAuthSuccessDetail', {
                  baseUrl: testResult.data.base_url,
                  username: testResult.data.username || username || 'GitHub',
                  count: testResult.data.repository_count,
                })
              : testResult.message
            : t('testIdleDescription')
        }
        badge={
          testResult?.ok
            ? t('testRepoBadge', { count: testResult.data.repository_count })
            : undefined
        }
        actionLabel={t('testConnection')}
        loading={testing}
        disabled={!connected || dirty}
        onTest={onTestConnection}
      />
    </SettingsSection>
  )
}
