import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import {
  Badge,
  buildPluginConfigPath,
  Button,
  formatParamValueForTextInput,
  normalizeGitRepoUrlForMatch,
  SearchableSelect,
  TemplateInput,
  useCurrentProjectId,
  useProjectGitRepositories,
  type PluginParamControlInputProps,
  type ProjectGitRepository,
} from '@tasknexus/plugin-sdk'

const TEMPLATE_PATTERN = /\$\{[^}]+\}/
const TEMPLATE_HINT = '${...}'

function useDebouncedKeyword(keyword: string, delay = 250) {
  const [debounced, setDebounced] = useState(keyword)
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(keyword), delay)
    return () => window.clearTimeout(timer)
  }, [keyword, delay])
  return debounced
}

function useScopedGitHubRepositories(projectId?: number | string | null) {
  const fallbackProjectId = useCurrentProjectId()
  const resolvedProjectId =
    projectId !== undefined && projectId !== null && String(projectId).trim() !== ''
      ? projectId
      : fallbackProjectId
  const [keyword, setKeyword] = useState('')
  const debounced = useDebouncedKeyword(keyword)
  const query = useProjectGitRepositories(resolvedProjectId, debounced)
  const cacheRef = useRef<Map<string, ProjectGitRepository>>(new Map())

  const providers = query.data?.providers ?? []
  const githubConfigured = providers.some((item) => item.key === 'github')
  const liveRepositories = (query.data?.repositories ?? []).filter(
    (repo) => repo.provider === 'github' || !repo.provider,
  )
  for (const repo of liveRepositories) {
    cacheRef.current.set(String(repo.id), repo)
    cacheRef.current.set(normalizeGitRepoUrlForMatch(repo.repo_url), repo)
  }

  return {
    projectId: resolvedProjectId,
    configured: githubConfigured,
    repositories: liveRepositories,
    knownById: (id: string) => cacheRef.current.get(id),
    knownByUrl: (url: string) => cacheRef.current.get(normalizeGitRepoUrlForMatch(url)),
    loading: query.isFetching,
    isError: query.isError,
    setKeyword,
    refetch: query.refetch,
  }
}

function parseRepoUrlsList(value: unknown): string[] {
  if (Array.isArray(value)) {
    return value.map((item) => String(item ?? '').trim()).filter(Boolean)
  }
  if (typeof value === 'string') {
    const trimmed = value.trim()
    if (!trimmed || TEMPLATE_PATTERN.test(trimmed)) return []
    try {
      const parsed = JSON.parse(trimmed)
      if (Array.isArray(parsed)) {
        return parsed.map((item) => String(item ?? '').trim()).filter(Boolean)
      }
    } catch {
      return trimmed
        .split(',')
        .map((item) => item.trim())
        .filter(Boolean)
    }
  }
  return []
}

function UnconfiguredNotice({ projectId }: { projectId: number | string | null }) {
  const { t } = useTranslation('github')
  const configPath = projectId
    ? buildPluginConfigPath('github', { scope: 'project', section: 'oauth', projectId })
    : ''
  return (
    <div className="flex flex-wrap items-center gap-1.5 text-text-tertiary system-xs-regular">
      <span>{t('paramControl.unconfiguredHint')}</span>
      {configPath && (
        <Link to={configPath} className="text-text-accent hover:underline">
          {t('paramControl.goToConfig')}
        </Link>
      )}
    </div>
  )
}

export function GitHubProjectIdInput({
  value,
  onChange,
  placeholder,
  projectId,
  variables,
  disabled,
}: PluginParamControlInputProps) {
  const { t } = useTranslation('github')
  const repoState = useScopedGitHubRepositories(projectId)
  const textValue = formatParamValueForTextInput(value)
  const isTemplate = TEMPLATE_PATTERN.test(textValue)
  const numericId = !isTemplate && /^\d+$/.test(textValue.trim()) ? textValue.trim() : ''

  const options = useMemo(() => {
    const mapped = repoState.repositories.map((repo) => ({
      value: String(repo.id),
      label: repo.full_path,
      description: `#${repo.id} · ${repo.repo_url}`,
      icon: 'icon-[ri--github-line]',
    }))
    if (numericId && !mapped.some((item) => item.value === numericId)) {
      const cached = repoState.knownById(numericId)
      mapped.unshift({
        value: numericId,
        label: cached ? cached.full_path : `#${numericId}`,
        description: cached ? `#${cached.id} · ${cached.repo_url}` : `#${numericId}`,
        icon: 'icon-[ri--github-line]',
      })
    }
    return mapped
  }, [repoState.repositories, numericId, repoState])

  const handleManualChange = (raw: string) => {
    const trimmed = raw.trim()
    if (!trimmed) {
      onChange('')
      return
    }
    if (!TEMPLATE_PATTERN.test(trimmed) && /^\d+$/.test(trimmed)) {
      onChange(Number(trimmed))
      return
    }
    onChange(raw)
  }

  return (
    <div className="flex flex-col gap-1.5">
      {repoState.configured && (
        <div className="flex items-center gap-1.5">
          <div className="min-w-0 flex-1">
            <SearchableSelect
              value={numericId || null}
              options={options}
              loading={repoState.loading}
              disabled={disabled}
              clearable
              placeholder={t('paramControl.selectRepo')}
              searchPlaceholder={t('paramControl.searchRepo')}
              emptyText={t('paramControl.emptyRepos')}
              onSearchChange={repoState.setKeyword}
              onChange={(selected: string | null) => {
                if (!selected) {
                  onChange('')
                  return
                }
                const parsed = Number(selected)
                onChange(Number.isFinite(parsed) ? parsed : selected)
              }}
            />
          </div>
          <Button
            size="medium"
            variant="secondary"
            disabled={disabled || repoState.loading}
            onClick={() => void repoState.refetch()}
          >
            {t('paramControl.refresh')}
          </Button>
        </div>
      )}
      <TemplateInput
        value={textValue}
        onChange={handleManualChange}
        variables={variables}
        disabled={disabled}
        placeholder={
          placeholder ?? t('paramControl.manualProjectPlaceholder', { template: TEMPLATE_HINT })
        }
      />
      {!repoState.configured && !repoState.loading && (
        <UnconfiguredNotice projectId={repoState.projectId} />
      )}
      {repoState.isError && (
        <p className="text-text-warning system-xs-regular">{t('paramControl.loadFailed')}</p>
      )}
    </div>
  )
}

export function GitHubRepositoryUrlInput({
  value,
  onChange,
  placeholder,
  projectId,
  variables,
  disabled,
}: PluginParamControlInputProps) {
  const { t } = useTranslation('github')
  const repoState = useScopedGitHubRepositories(projectId)
  const textValue = formatParamValueForTextInput(value)
  const isTemplate = TEMPLATE_PATTERN.test(textValue)
  const normalizedCurrent = !isTemplate ? normalizeGitRepoUrlForMatch(textValue) : ''

  const { options, matchedValue } = useMemo(() => {
    let resolvedValue: string | null = null
    const mapped = repoState.repositories.map((repo) => {
      if (normalizedCurrent && normalizeGitRepoUrlForMatch(repo.repo_url) === normalizedCurrent) {
        resolvedValue = repo.repo_url
      }
      return {
        value: repo.repo_url,
        label: repo.full_path,
        description: repo.repo_url,
        icon: 'icon-[ri--github-line]',
      }
    })
    if (textValue.trim() && !isTemplate && !resolvedValue) {
      const cached = repoState.knownByUrl(textValue)
      resolvedValue = cached ? cached.repo_url : textValue.trim()
      mapped.unshift({
        value: resolvedValue,
        label: cached ? cached.full_path : textValue.trim(),
        description: resolvedValue,
        icon: 'icon-[ri--github-line]',
      })
    }
    return { options: mapped, matchedValue: resolvedValue }
  }, [repoState.repositories, textValue, isTemplate, normalizedCurrent, repoState])

  return (
    <div className="flex flex-col gap-1.5">
      {repoState.configured && (
        <div className="flex items-center gap-1.5">
          <div className="min-w-0 flex-1">
            <SearchableSelect
              value={matchedValue}
              options={options}
              loading={repoState.loading}
              disabled={disabled}
              clearable
              placeholder={t('paramControl.selectRepo')}
              searchPlaceholder={t('paramControl.searchRepo')}
              emptyText={t('paramControl.emptyRepos')}
              onSearchChange={repoState.setKeyword}
              onChange={(selected: string | null) => onChange(selected ?? '')}
            />
          </div>
          <Button
            size="medium"
            variant="secondary"
            disabled={disabled || repoState.loading}
            onClick={() => void repoState.refetch()}
          >
            {t('paramControl.refresh')}
          </Button>
        </div>
      )}
      <TemplateInput
        value={textValue}
        onChange={onChange}
        variables={variables}
        disabled={disabled}
        placeholder={
          placeholder ?? t('paramControl.manualRepoPlaceholder', { template: TEMPLATE_HINT })
        }
      />
      {!repoState.configured && !repoState.loading && (
        <UnconfiguredNotice projectId={repoState.projectId} />
      )}
      {repoState.isError && (
        <p className="text-text-warning system-xs-regular">{t('paramControl.loadFailed')}</p>
      )}
    </div>
  )
}

export function GitHubRepositoriesInput({
  value,
  onChange,
  placeholder,
  projectId,
  variables,
  disabled,
}: PluginParamControlInputProps) {
  const { t } = useTranslation('github')
  const repoState = useScopedGitHubRepositories(projectId)
  const textValue = formatParamValueForTextInput(value)
  const isTemplate = TEMPLATE_PATTERN.test(textValue)
  const selectedUrls = useMemo(() => (isTemplate ? [] : parseRepoUrlsList(value)), [value, isTemplate])

  const options = useMemo(
    () =>
      repoState.repositories
        .filter(
          (repo) =>
            !selectedUrls.some(
              (url) => normalizeGitRepoUrlForMatch(url) === normalizeGitRepoUrlForMatch(repo.repo_url),
            ),
        )
        .map((repo) => ({
          value: repo.repo_url,
          label: repo.full_path,
          description: repo.repo_url,
          icon: 'icon-[ri--github-line]',
        })),
    [repoState.repositories, selectedUrls],
  )

  const addUrl = (url: string | null) => {
    if (!url) return
    const next = [...selectedUrls, url]
    onChange(next)
  }

  const removeUrl = (target: string) => {
    const next = selectedUrls.filter((item) => item !== target)
    onChange(next)
  }

  return (
    <div className="flex flex-col gap-1.5">
      {selectedUrls.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          {selectedUrls.map((url) => {
            const cached = repoState.knownByUrl(url)
            return (
              <Badge key={url} tone="accent" className="inline-flex items-center gap-1">
                <span>{cached ? cached.full_path : url}</span>
                {!disabled && (
                  <button
                    type="button"
                    aria-label={`移除 ${url}`}
                    className="inline-flex cursor-pointer items-center text-text-tertiary hover:text-text-destructive"
                    onClick={() => removeUrl(url)}
                  >
                    <span className="icon-[ri--close-line] size-3" />
                  </button>
                )}
              </Badge>
            )
          })}
          {!disabled && (
            <Button size="small" variant="ghost" onClick={() => onChange([])}>
              {t('paramControl.clearAll')}
            </Button>
          )}
        </div>
      )}
      {repoState.configured && (
        <div className="flex items-center gap-1.5">
          <div className="min-w-0 flex-1">
            <SearchableSelect
              value={null}
              options={options}
              loading={repoState.loading}
              disabled={disabled}
              placeholder={
                selectedUrls.length > 0
                  ? t('paramControl.selectedCount', { count: selectedUrls.length })
                  : t('paramControl.selectRepo')
              }
              searchPlaceholder={t('paramControl.searchRepo')}
              emptyText={t('paramControl.emptyRepos')}
              onSearchChange={repoState.setKeyword}
              onChange={addUrl}
            />
          </div>
          <Button
            size="medium"
            variant="secondary"
            disabled={disabled || repoState.loading}
            onClick={() => void repoState.refetch()}
          >
            {t('paramControl.refresh')}
          </Button>
        </div>
      )}
      <TemplateInput
        value={isTemplate ? textValue : selectedUrls.join(', ')}
        onChange={(raw: string) => {
          if (TEMPLATE_PATTERN.test(raw)) {
            onChange(raw)
            return
          }
          onChange(parseRepoUrlsList(raw))
        }}
        variables={variables}
        disabled={disabled}
        placeholder={
          placeholder ?? t('paramControl.manualReposPlaceholder', { template: TEMPLATE_HINT })
        }
      />
      {!repoState.configured && !repoState.loading && (
        <UnconfiguredNotice projectId={repoState.projectId} />
      )}
      {repoState.isError && (
        <p className="text-text-warning system-xs-regular">{t('paramControl.loadFailed')}</p>
      )}
    </div>
  )
}
