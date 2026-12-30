import type {
  PluginWorkflowTriggerDefinition,
  PluginWorkflowTriggerOutputDefinition,
} from '@tasknexus/plugin-sdk'
import { GitHubTriggerConfigPanel } from './github-trigger-config-panel'

const REPO_OUTPUTS: PluginWorkflowTriggerOutputDefinition[] = [
  { key: 'event_type', name: '事件类型', type: 'string', defaultContextKey: 'github_event_type' },
  { key: 'repo_id', name: '仓库 ID', type: 'int', defaultContextKey: 'github_repo_id' },
  { key: 'repo_name', name: '仓库名', type: 'string', defaultContextKey: 'github_repo_name' },
  { key: 'repo_path', name: '仓库路径 (owner/repo)', type: 'string', defaultContextKey: 'github_repo_path' },
  { key: 'repo_url', name: '仓库地址', type: 'string', defaultContextKey: 'github_repo_url' },
]

const RAW_OUTPUT: PluginWorkflowTriggerOutputDefinition = {
  key: 'raw_payload',
  name: '原始事件 JSON',
  type: 'dict',
}

function summarizeRepo(config: Record<string, unknown>, extraTags: string[]) {
  const tags: string[] = []
  const repoPath = String(config.repository_path ?? '').trim()
  if (repoPath) tags.push(repoPath)
  else if (config.repository_id) tags.push(`#${String(config.repository_id)}`)
  extraTags.forEach((tag) => {
    if (tag) tags.push(tag)
  })
  return tags.length > 0 ? { tags } : null
}

function validateAutoRepo(config: Record<string, unknown>, syncMode: 'auto' | 'manual'): string[] {
  if (syncMode === 'auto' && !config.repository_id && !String(config.repository_path ?? '').trim()) {
    return ['自动同步模式必须先选择目标 GitHub 仓库']
  }
  return []
}

function joinList(value: unknown): string {
  if (!Array.isArray(value) || value.length === 0) return ''
  return value.map((item) => String(item)).join(', ')
}

export const GITHUB_WORKFLOW_TRIGGERS: PluginWorkflowTriggerDefinition[] = [
  {
    type: 'push',
    labelKey: 'triggers.push.label',
    descriptionKey: 'triggers.push.description',
    namespace: 'github',
    icon: 'icon-[ri--github-line]',
    kind: 'webhook',
    supportsAutoSync: true,
    defaultConfig: () => ({
      repository_id: null,
      repository_path: '',
      repository_url: '',
      enable_ssl_verification: true,
      branch_patterns: [],
      branch_exclude_patterns: [],
      path_include_patterns: [],
      path_exclude_patterns: [],
      author_patterns: [],
      commit_message_pattern: '',
      ignore_branch_delete: true,
      ignore_skip_ci: true,
    }),
    outputs: [
      ...REPO_OUTPUTS,
      { key: 'branch', name: '推送分支名', type: 'string', defaultContextKey: 'github_branch' },
      { key: 'ref', name: '原始 Git Ref', type: 'string', defaultContextKey: 'github_ref' },
      { key: 'before_sha', name: '推送前 SHA', type: 'string', defaultContextKey: 'github_before_sha' },
      { key: 'commit_sha', name: '最新提交 SHA', type: 'string', defaultContextKey: 'github_commit_sha' },
      { key: 'commit_short_sha', name: '最新提交短 SHA', type: 'string', defaultContextKey: 'github_commit_short_sha' },
      { key: 'commit_message', name: '提交说明', type: 'string', defaultContextKey: 'github_commit_message' },
      { key: 'commit_title', name: '提交标题', type: 'string', defaultContextKey: 'github_commit_title' },
      { key: 'commit_url', name: '提交链接', type: 'string', defaultContextKey: 'github_commit_url' },
      { key: 'pusher_name', name: '推送人姓名', type: 'string', defaultContextKey: 'github_pusher_name' },
      { key: 'pusher_username', name: '推送人用户名', type: 'string', defaultContextKey: 'github_pusher_username' },
      { key: 'pusher_email', name: '推送人邮箱', type: 'string', defaultContextKey: 'github_pusher_email' },
      { key: 'changed_files', name: '变更文件列表', type: 'list', defaultContextKey: 'github_changed_files' },
      { key: 'commits_count', name: '提交数量', type: 'int', defaultContextKey: 'github_commits_count' },
      RAW_OUTPUT,
    ],
    summarize: (config) => summarizeRepo(config, [joinList(config.branch_patterns)]),
    validate: validateAutoRepo,
    configComponent: GitHubTriggerConfigPanel,
  },
  {
    type: 'pull_request',
    labelKey: 'triggers.pullRequest.label',
    descriptionKey: 'triggers.pullRequest.description',
    namespace: 'github',
    icon: 'icon-[ri--git-pull-request-line]',
    kind: 'webhook',
    supportsAutoSync: true,
    defaultConfig: () => ({
      repository_id: null,
      repository_path: '',
      repository_url: '',
      enable_ssl_verification: true,
      actions: ['opened', 'synchronize'],
      source_branch_patterns: [],
      target_branch_patterns: [],
      label_patterns: [],
      skip_draft: true,
    }),
    outputs: [
      ...REPO_OUTPUTS,
      { key: 'pr_number', name: 'PR 编号 (#number)', type: 'int', defaultContextKey: 'github_pr_number' },
      { key: 'pr_id', name: 'PR 全局 ID', type: 'int', defaultContextKey: 'github_pr_id' },
      { key: 'pr_action', name: 'PR 动作', type: 'string', defaultContextKey: 'github_pr_action' },
      { key: 'pr_state', name: 'PR 状态', type: 'string', defaultContextKey: 'github_pr_state' },
      { key: 'pr_merged', name: '是否已合并', type: 'bool', defaultContextKey: 'github_pr_merged' },
      { key: 'pr_title', name: 'PR 标题', type: 'string', defaultContextKey: 'github_pr_title' },
      { key: 'pr_body', name: 'PR 描述', type: 'string', defaultContextKey: 'github_pr_body' },
      { key: 'pr_url', name: 'PR 链接', type: 'string', defaultContextKey: 'github_pr_url' },
      { key: 'source_branch', name: '源分支', type: 'string', defaultContextKey: 'github_source_branch' },
      { key: 'target_branch', name: '目标分支', type: 'string', defaultContextKey: 'github_target_branch' },
      { key: 'head_sha', name: '最新提交 SHA', type: 'string', defaultContextKey: 'github_commit_sha' },
      { key: 'author_username', name: '操作人用户名', type: 'string', defaultContextKey: 'github_author_username' },
      { key: 'labels', name: 'PR 标签列表', type: 'list', defaultContextKey: 'github_pr_labels' },
      { key: 'is_draft', name: '是否为草稿', type: 'bool', defaultContextKey: 'github_pr_is_draft' },
      RAW_OUTPUT,
    ],
    summarize: (config) =>
      summarizeRepo(config, [joinList(config.actions), joinList(config.target_branch_patterns)]),
    validate: validateAutoRepo,
    configComponent: GitHubTriggerConfigPanel,
  },
  {
    type: 'tag_push',
    labelKey: 'triggers.tagPush.label',
    descriptionKey: 'triggers.tagPush.description',
    namespace: 'github',
    icon: 'icon-[ri--price-tag-3-line]',
    kind: 'webhook',
    supportsAutoSync: true,
    defaultConfig: () => ({
      repository_id: null,
      repository_path: '',
      repository_url: '',
      enable_ssl_verification: true,
      tag_patterns: [],
      tag_exclude_patterns: [],
      ignore_tag_delete: true,
    }),
    outputs: [
      ...REPO_OUTPUTS,
      { key: 'tag_name', name: '标签名', type: 'string', defaultContextKey: 'github_tag_name' },
      { key: 'ref', name: '原始 Git Ref', type: 'string', defaultContextKey: 'github_ref' },
      { key: 'commit_sha', name: '标签指向 SHA', type: 'string', defaultContextKey: 'github_commit_sha' },
      { key: 'commit_short_sha', name: '标签短 SHA', type: 'string', defaultContextKey: 'github_commit_short_sha' },
      { key: 'pusher_name', name: '推送人姓名', type: 'string', defaultContextKey: 'github_pusher_name' },
      { key: 'pusher_username', name: '推送人用户名', type: 'string', defaultContextKey: 'github_pusher_username' },
      RAW_OUTPUT,
    ],
    summarize: (config) => summarizeRepo(config, [joinList(config.tag_patterns)]),
    validate: validateAutoRepo,
    configComponent: GitHubTriggerConfigPanel,
  },
  {
    type: 'workflow_run',
    labelKey: 'triggers.workflowRun.label',
    descriptionKey: 'triggers.workflowRun.description',
    namespace: 'github',
    icon: 'icon-[ri--git-commit-line]',
    kind: 'webhook',
    supportsAutoSync: true,
    defaultConfig: () => ({
      repository_id: null,
      repository_path: '',
      repository_url: '',
      enable_ssl_verification: true,
      conclusions: ['success'],
      workflow_patterns: [],
      branch_patterns: [],
      events: [],
    }),
    outputs: [
      ...REPO_OUTPUTS,
      { key: 'run_id', name: '运行 ID', type: 'int', defaultContextKey: 'github_run_id' },
      { key: 'run_number', name: '运行序号', type: 'int', defaultContextKey: 'github_run_number' },
      { key: 'workflow_name', name: '工作流名称', type: 'string', defaultContextKey: 'github_workflow_name' },
      { key: 'run_status', name: '运行状态', type: 'string', defaultContextKey: 'github_run_status' },
      { key: 'run_conclusion', name: '运行结论', type: 'string', defaultContextKey: 'github_run_conclusion' },
      { key: 'head_branch', name: '目标分支', type: 'string', defaultContextKey: 'github_head_branch' },
      { key: 'head_sha', name: '提交 SHA', type: 'string', defaultContextKey: 'github_commit_sha' },
      { key: 'trigger_event', name: '触发事件', type: 'string', defaultContextKey: 'github_trigger_event' },
      { key: 'run_url', name: '运行链接', type: 'string', defaultContextKey: 'github_run_url' },
      { key: 'actor', name: '触发人', type: 'string', defaultContextKey: 'github_actor' },
      RAW_OUTPUT,
    ],
    summarize: (config) =>
      summarizeRepo(config, [joinList(config.conclusions), joinList(config.branch_patterns)]),
    validate: validateAutoRepo,
    configComponent: GitHubTriggerConfigPanel,
  },
  {
    type: 'release',
    labelKey: 'triggers.release.label',
    descriptionKey: 'triggers.release.description',
    namespace: 'github',
    icon: 'icon-[ri--rocket-2-line]',
    kind: 'webhook',
    supportsAutoSync: true,
    defaultConfig: () => ({
      repository_id: null,
      repository_path: '',
      repository_url: '',
      enable_ssl_verification: true,
      actions: ['published'],
      tag_patterns: [],
      skip_draft: true,
      skip_prerelease: false,
    }),
    outputs: [
      ...REPO_OUTPUTS,
      { key: 'release_id', name: 'Release ID', type: 'int', defaultContextKey: 'github_release_id' },
      { key: 'release_action', name: '发布动作', type: 'string', defaultContextKey: 'github_release_action' },
      { key: 'release_name', name: '发布名称', type: 'string', defaultContextKey: 'github_release_name' },
      { key: 'tag_name', name: '关联标签名', type: 'string', defaultContextKey: 'github_tag_name' },
      { key: 'release_body', name: '发布说明', type: 'string', defaultContextKey: 'github_release_body' },
      { key: 'release_url', name: '发布链接', type: 'string', defaultContextKey: 'github_release_url' },
      { key: 'target_commitish', name: '目标分支/SHA', type: 'string', defaultContextKey: 'github_target_commitish' },
      { key: 'is_draft', name: '是否草稿', type: 'bool', defaultContextKey: 'github_release_is_draft' },
      { key: 'is_prerelease', name: '是否预发布', type: 'bool', defaultContextKey: 'github_release_is_prerelease' },
      { key: 'published_at', name: '发布时间', type: 'string', defaultContextKey: 'github_published_at' },
      RAW_OUTPUT,
    ],
    summarize: (config) =>
      summarizeRepo(config, [joinList(config.actions), joinList(config.tag_patterns)]),
    validate: validateAutoRepo,
    configComponent: GitHubTriggerConfigPanel,
  },
]
