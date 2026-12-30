import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import {
  Alert,
  buildPluginConfigPath,
  Button,
  Checkbox,
  Field,
  Input,
  MultiSelect,
  PanelSection,
  SearchableSelect,
  useProjectGitRepositories,
  type PluginWorkflowTriggerConfigPanelProps,
  type ProjectGitRepository,
} from '@tasknexus/plugin-sdk'
import {
  asStringList,
  PatternTagInput,
  PR_ACTION_OPTIONS,
  RELEASE_ACTION_OPTIONS,
  WORKFLOW_CONCLUSION_OPTIONS,
  WORKFLOW_EVENT_OPTIONS,
} from './github-trigger-fields'

function useDebouncedSearch(keyword: string, delay = 250) {
  const [debounced, setDebounced] = useState(keyword)
  useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(keyword), delay)
    return () => window.clearTimeout(timer)
  }, [keyword, delay])
  return debounced
}

export function GitHubTriggerConfigPanel({
  projectId,
  triggerType,
  config,
  syncMode,
  readOnly,
  onConfigChange,
}: PluginWorkflowTriggerConfigPanelProps) {
  const { t } = useTranslation('github')
  const [keyword, setKeyword] = useState('')
  const debouncedKeyword = useDebouncedSearch(keyword)
  const repoQuery = useProjectGitRepositories(projectId, debouncedKeyword)
  const cacheRef = useRef<Map<string, ProjectGitRepository>>(new Map())

  const providers = repoQuery.data?.providers ?? []
  const configured = providers.some((item) => item.key === 'github')
  const repositories = (repoQuery.data?.repositories ?? []).filter(
    (repo) => repo.provider === 'github' || !repo.provider,
  )
  repositories.forEach((repo) => {
    cacheRef.current.set(String(repo.id), repo)
  })

  const repositoryId =
    config.repository_id !== undefined &&
    config.repository_id !== null &&
    String(config.repository_id).trim() !== ''
      ? String(config.repository_id)
      : ''
  const repositoryPath = String(config.repository_path ?? '')

  const repoOptions = useMemo(() => {
    const mapped = repositories.map((repo) => ({
      value: String(repo.id),
      label: repo.full_path,
      description: `#${repo.id} · ${repo.repo_url}`,
      icon: 'icon-[ri--github-line]',
    }))
    if (repositoryId && !mapped.some((item) => item.value === repositoryId)) {
      const cached = cacheRef.current.get(repositoryId)
      mapped.unshift({
        value: repositoryId,
        label: cached?.full_path || repositoryPath || `#${repositoryId}`,
        description: cached ? `#${cached.id} · ${cached.repo_url}` : `#${repositoryId}`,
        icon: 'icon-[ri--github-line]',
      })
    }
    return mapped
  }, [repositories, repositoryId, repositoryPath])

  const patch = (updates: Record<string, unknown>) => {
    onConfigChange({ ...config, ...updates })
  }

  const handleSelectRepository = (selectedId: string | null) => {
    if (!selectedId) {
      patch({ repository_id: null, repository_path: '', repository_url: '' })
      return
    }
    const repo = cacheRef.current.get(selectedId)
    const numericId = Number(selectedId)
    patch({
      repository_id: Number.isFinite(numericId) ? numericId : selectedId,
      repository_path: repo?.full_path ?? repositoryPath,
      repository_url: repo?.repo_url ?? String(config.repository_url ?? ''),
    })
  }

  const configPath = projectId
    ? buildPluginConfigPath('github', { scope: 'project', section: 'oauth', projectId })
    : ''

  return (
    <div className="flex flex-col gap-3">
      <PanelSection
        title={t('triggers.repositorySection')}
        tooltip={t('triggers.repositoryTooltip')}
      >
        <div className="flex flex-col gap-2.5">
          {!configured && !repoQuery.isFetching && (
            <Alert tone="warning">
              <span>{t('triggers.unconfiguredToken')}</span>
              {configPath && (
                <Link to={configPath} className="ml-1.5 text-text-accent hover:underline">
                  {t('paramControl.goToConfig')}
                </Link>
              )}
            </Alert>
          )}

          {configured && (
            <Field label={syncMode === 'auto' ? '目标 GitHub 仓库（必填）' : '目标 GitHub 仓库（可选）'}>
              <div className="flex items-center gap-1.5">
                <div className="min-w-0 flex-1">
                  <SearchableSelect
                    value={repositoryId || null}
                    options={repoOptions}
                    loading={repoQuery.isFetching}
                    disabled={readOnly}
                    clearable
                    placeholder={t('paramControl.selectRepo')}
                    searchPlaceholder={t('paramControl.searchRepo')}
                    emptyText={t('paramControl.emptyRepos')}
                    onSearchChange={setKeyword}
                    onChange={handleSelectRepository}
                  />
                </div>
                <Button
                  size="medium"
                  variant="secondary"
                  disabled={readOnly || repoQuery.isFetching}
                  onClick={() => void repoQuery.refetch()}
                >
                  {t('paramControl.refresh')}
                </Button>
              </div>
            </Field>
          )}

          {syncMode === 'manual' && (
            <Field
              label="仓库路径过滤（可选，支持通配符）"
              hint="组织级 Webhook 场景可填写如 TaskNexus/* 限制特定仓库触发；留空不限制。"
            >
              <Input
                size="small"
                disabled={readOnly}
                value={repositoryPath}
                placeholder="例如 TaskNexus/tasknexus-client-agent 或 TaskNexus/*"
                onChange={(event) => patch({ repository_path: event.target.value })}
              />
            </Field>
          )}

          {syncMode === 'auto' && (
            <Checkbox
              checked={config.enable_ssl_verification !== false}
              disabled={readOnly}
              label="启用 Webhook SSL 证书校验"
              onChange={(checked) => patch({ enable_ssl_verification: checked })}
            />
          )}
        </div>
      </PanelSection>

      {triggerType === 'github.push' && (
        <PanelSection title="Push 过滤条件">
          <div className="flex flex-col gap-3">
            <Field label="分支白名单（支持通配符）" hint="留空则匹配所有分支，例如 main、release/*">
              <PatternTagInput
                value={asStringList(config.branch_patterns)}
                placeholder="输入分支规则按回车添加，如 main, release/*"
                disabled={readOnly}
                onChange={(branch_patterns) => patch({ branch_patterns })}
              />
            </Field>
            <Field label="排除分支（可选）">
              <PatternTagInput
                value={asStringList(config.branch_exclude_patterns)}
                placeholder="如 wip/*, tmp/*"
                disabled={readOnly}
                onChange={(branch_exclude_patterns) => patch({ branch_exclude_patterns })}
              />
            </Field>
            <Field label="变更文件路径包含（可选）" hint="支持 ** 通配符，如 agent/**">
              <PatternTagInput
                value={asStringList(config.path_include_patterns)}
                placeholder="如 agent/**, Cargo.toml"
                disabled={readOnly}
                onChange={(path_include_patterns) => patch({ path_include_patterns })}
              />
            </Field>
            <Field label="变更文件路径排除（可选）">
              <PatternTagInput
                value={asStringList(config.path_exclude_patterns)}
                placeholder="如 docs/**, *.md"
                disabled={readOnly}
                onChange={(path_exclude_patterns) => patch({ path_exclude_patterns })}
              />
            </Field>
            <Field label="推送人白名单（可选）">
              <PatternTagInput
                value={asStringList(config.author_patterns)}
                placeholder="输入 GitHub 用户名或邮箱通配符"
                disabled={readOnly}
                onChange={(author_patterns) => patch({ author_patterns })}
              />
            </Field>
            <Field label="提交信息正则（可选）">
              <Input
                size="small"
                disabled={readOnly}
                value={String(config.commit_message_pattern ?? '')}
                placeholder="例如 ^feat|^release"
                onChange={(event) => patch({ commit_message_pattern: event.target.value })}
              />
            </Field>
            <Checkbox
              checked={config.ignore_branch_delete !== false}
              disabled={readOnly}
              label="忽略删除分支事件"
              onChange={(checked) => patch({ ignore_branch_delete: checked })}
            />
            <Checkbox
              checked={config.ignore_skip_ci !== false}
              disabled={readOnly}
              label="忽略包含 [skip ci] 的提交"
              onChange={(checked) => patch({ ignore_skip_ci: checked })}
            />
          </div>
        </PanelSection>
      )}

      {triggerType === 'github.pull_request' && (
        <PanelSection title="Pull Request 过滤条件">
          <div className="flex flex-col gap-3">
            <Field label="触发动作">
              <MultiSelect
                value={asStringList(config.actions)}
                options={PR_ACTION_OPTIONS}
                disabled={readOnly}
                onChange={(actions) => patch({ actions })}
              />
            </Field>
            <Field label="源分支过滤（可选）">
              <PatternTagInput
                value={asStringList(config.source_branch_patterns)}
                placeholder="如 feat/*, fix/*"
                disabled={readOnly}
                onChange={(source_branch_patterns) => patch({ source_branch_patterns })}
              />
            </Field>
            <Field label="目标分支过滤（可选）">
              <PatternTagInput
                value={asStringList(config.target_branch_patterns)}
                placeholder="如 main, develop"
                disabled={readOnly}
                onChange={(target_branch_patterns) => patch({ target_branch_patterns })}
              />
            </Field>
            <Field label="PR 标签过滤（可选）">
              <PatternTagInput
                value={asStringList(config.label_patterns)}
                placeholder="如 release, ready"
                disabled={readOnly}
                onChange={(label_patterns) => patch({ label_patterns })}
              />
            </Field>
            <Checkbox
              checked={config.skip_draft !== false}
              disabled={readOnly}
              label="跳过 Draft 草稿 PR"
              onChange={(checked) => patch({ skip_draft: checked })}
            />
          </div>
        </PanelSection>
      )}

      {triggerType === 'github.tag_push' && (
        <PanelSection title="Tag Push 过滤条件">
          <div className="flex flex-col gap-3">
            <Field label="标签白名单（支持通配符）" hint="例如 v*、v1.*">
              <PatternTagInput
                value={asStringList(config.tag_patterns)}
                placeholder="输入标签规则按回车添加，如 v*"
                disabled={readOnly}
                onChange={(tag_patterns) => patch({ tag_patterns })}
              />
            </Field>
            <Field label="排除标签（可选）">
              <PatternTagInput
                value={asStringList(config.tag_exclude_patterns)}
                placeholder="如 *-alpha, *-dev"
                disabled={readOnly}
                onChange={(tag_exclude_patterns) => patch({ tag_exclude_patterns })}
              />
            </Field>
            <Checkbox
              checked={config.ignore_tag_delete !== false}
              disabled={readOnly}
              label="忽略删除标签事件"
              onChange={(checked) => patch({ ignore_tag_delete: checked })}
            />
          </div>
        </PanelSection>
      )}

      {triggerType === 'github.workflow_run' && (
        <PanelSection title="GitHub Actions 过滤条件">
          <div className="flex flex-col gap-3">
            <Field label="触发结论">
              <MultiSelect
                value={asStringList(config.conclusions)}
                options={WORKFLOW_CONCLUSION_OPTIONS}
                disabled={readOnly}
                onChange={(conclusions) => patch({ conclusions })}
              />
            </Field>
            <Field label="工作流名称过滤（可选）">
              <PatternTagInput
                value={asStringList(config.workflow_patterns)}
                placeholder="如 Build Release*"
                disabled={readOnly}
                onChange={(workflow_patterns) => patch({ workflow_patterns })}
              />
            </Field>
            <Field label="分支过滤（可选）">
              <PatternTagInput
                value={asStringList(config.branch_patterns)}
                placeholder="如 main, release/*"
                disabled={readOnly}
                onChange={(branch_patterns) => patch({ branch_patterns })}
              />
            </Field>
            <Field label="触发来源事件（可选）">
              <MultiSelect
                value={asStringList(config.events)}
                options={WORKFLOW_EVENT_OPTIONS}
                disabled={readOnly}
                onChange={(events) => patch({ events })}
              />
            </Field>
          </div>
        </PanelSection>
      )}

      {triggerType === 'github.release' && (
        <PanelSection title="Release 过滤条件">
          <div className="flex flex-col gap-3">
            <Field label="触发动作">
              <MultiSelect
                value={asStringList(config.actions)}
                options={RELEASE_ACTION_OPTIONS}
                disabled={readOnly}
                onChange={(actions) => patch({ actions })}
              />
            </Field>
            <Field label="关联标签过滤（可选）">
              <PatternTagInput
                value={asStringList(config.tag_patterns)}
                placeholder="如 v*"
                disabled={readOnly}
                onChange={(tag_patterns) => patch({ tag_patterns })}
              />
            </Field>
            <Checkbox
              checked={config.skip_draft !== false}
              disabled={readOnly}
              label="跳过草稿 Release"
              onChange={(checked) => patch({ skip_draft: checked })}
            />
            <Checkbox
              checked={config.skip_prerelease === true}
              disabled={readOnly}
              label="跳过预发布 Pre-release"
              onChange={(checked) => patch({ skip_prerelease: checked })}
            />
          </div>
        </PanelSection>
      )}
    </div>
  )
}
