import { useTranslation } from 'react-i18next'
import {
  Badge,
  Button,
  ConnectionTestBar,
  Field,
  Input,
  SearchableSelect,
  SecretField,
  SettingsSection,
  Textarea,
} from '@tasknexus/plugin-sdk'
import type {
  GitHubAppInstallation,
  GitHubProjectConfig,
  GitHubTestConnectionResult,
} from '@/service/github'

type GitHubAppSectionProps = {
  appId: string
  installationId: string
  privateKey: string
  clearPrivateKey: boolean
  clientId: string
  clientSecret: string
  redirectUri: string
  savedConfig?: Partial<GitHubProjectConfig> | null
  installations: GitHubAppInstallation[]
  detecting: boolean
  testing: boolean
  testResult:
    | { ok: true; data: GitHubTestConnectionResult }
    | { ok: false; message: string }
    | null
  defaultRedirectUri: string
  onAppIdChange: (value: string) => void
  onInstallationIdChange: (value: string) => void
  onPrivateKeyChange: (value: string) => void
  onClearPrivateKey: () => void
  onDetectInstallations: () => void
  onTestConnection: () => void
  onClientIdChange: (value: string) => void
  onClientSecretChange: (value: string) => void
  onRedirectUriChange: (value: string) => void
}

export function GitHubAppSection({
  appId,
  installationId,
  privateKey,
  clearPrivateKey,
  clientId,
  clientSecret,
  redirectUri,
  savedConfig,
  installations,
  detecting,
  testing,
  testResult,
  defaultRedirectUri,
  onAppIdChange,
  onInstallationIdChange,
  onPrivateKeyChange,
  onClearPrivateKey,
  onDetectInstallations,
  onTestConnection,
  onClientIdChange,
  onClientSecretChange,
  onRedirectUriChange,
}: GitHubAppSectionProps) {
  const { t } = useTranslation('githubSettings')
  const hasSavedKey = Boolean(savedConfig?.has_app_private_key)
  const effectiveHasKey = Boolean(privateKey.trim() || (hasSavedKey && !clearPrivateKey))
  const canDetect = Boolean(appId.trim() && effectiveHasKey)
  const canTest = Boolean(canDetect && installationId.trim())
  const maskedClientSecret = savedConfig?.client_secret ?? ''
  const hasSavedClientSecret = Boolean(savedConfig?.has_client_secret || maskedClientSecret)

  const installationOptions = installations.map((item) => ({
    value: item.id,
    label: `${item.account_login || 'Account'} (#${item.id})`,
    description: `${item.account_type || item.target_type} · ${item.repository_selection || 'selected'}`,
    icon: 'icon-[ri--github-line]',
  }))

  return (
    <div className="flex flex-col gap-5">
      <SettingsSection
        icon="icon-[ri--apps-2-line]"
        iconTone="accent"
        title={t('appTitle')}
        description={t('appDescription')}
        badge={
          <Badge size="small" tone={savedConfig?.github_app_configured ? 'green' : 'gray'}>
            {savedConfig?.github_app_configured ? t('appStatusReady') : t('appStatusIncomplete')}
          </Badge>
        }
      >
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          <Field label={t('appIdLabel')}>
            <Input
              value={appId}
              placeholder={t('appIdPlaceholder')}
              onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
                onAppIdChange(event.target.value)
              }
            />
          </Field>

          <Field
            label={t('installationIdLabel')}
            action={
              <Button
                size="small"
                variant="ghost-accent"
                disabled={!canDetect || detecting}
                loading={detecting}
                onClick={onDetectInstallations}
              >
                {t('detectInstallations')}
              </Button>
            }
          >
            <Input
              value={installationId}
              placeholder={t('installationIdPlaceholder')}
              onChange={(event: React.ChangeEvent<HTMLInputElement>) =>
                onInstallationIdChange(event.target.value)
              }
            />
          </Field>
        </div>

        {installationOptions.length > 0 && (
          <Field label={t('detectInstallationsSelect')}>
            <SearchableSelect
              value={installationId || null}
              options={installationOptions}
              clearable
              placeholder={t('detectInstallationsSelect')}
              onChange={(selected: string | null) => {
                if (selected) onInstallationIdChange(selected)
              }}
            />
          </Field>
        )}

        <Field
          label={t('privateKeyLabel')}
          hint={
            clearPrivateKey
              ? t('privateKeyClearedHint')
              : hasSavedKey
                ? t('privateKeyKeepHint')
                : undefined
          }
          action={
            hasSavedKey && !clearPrivateKey ? (
              <div className="flex items-center gap-2">
                <Badge size="small" tone="green">
                  {t('privateKeyConfiguredBadge')}
                </Badge>
                <Button size="small" variant="ghost" onClick={onClearPrivateKey}>
                  {t('clearPrivateKey')}
                </Button>
              </div>
            ) : undefined
          }
        >
          <Textarea
            rows={5}
            value={privateKey}
            placeholder={t('privateKeyPlaceholder')}
            onChange={(event: React.ChangeEvent<HTMLTextAreaElement>) =>
              onPrivateKeyChange(event.target.value)
            }
          />
        </Field>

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
                ? t('testAppSuccessDetail', {
                    baseUrl: testResult.data.base_url,
                    appName: testResult.data.app_name || `App #${appId}`,
                    installationId: testResult.data.installation_id || installationId,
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
          disabled={!canTest}
          onTest={onTestConnection}
        />
      </SettingsSection>

      <SettingsSection
        icon="icon-[ri--user-settings-line]"
        iconTone="neutral"
        title={t('appOptionalOAuthTitle')}
        description={t('appOptionalOAuthDesc')}
        badge={
          <Badge size="small" tone={savedConfig?.configured ? 'green' : 'gray'}>
            {savedConfig?.configured ? t('appStatusReady') : t('appStatusIncomplete')}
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
            masked={maskedClientSecret}
            configured={hasSavedClientSecret}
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
      </SettingsSection>
    </div>
  )
}
