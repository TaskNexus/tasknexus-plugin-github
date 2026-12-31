import { createElement, Fragment, type ReactNode } from 'react'
import { vi } from 'vitest'

export const http = {
  get: vi.fn(),
  post: vi.fn(),
  put: vi.fn(),
  patch: vi.fn(),
  delete: vi.fn(),
}

export const pluginsApi = {
  getProjectConfig: vi.fn(),
  updateProjectConfig: vi.fn(),
}

export const pluginKeys = {
  projectConfig: (projectId: unknown, pluginId: string) => ['plugin-config', projectId, pluginId],
}

export const useCurrentProjectId = () => 1

export const useProjectGitRepositories = vi.fn(() => ({
  data: {
    configured: true,
    providers: [{ key: 'github', label_zh: 'GitHub', label_en: 'GitHub', base_url: 'https://github.com' }],
    repositories: [
      {
        id: 101,
        name: 'tasknexus-client-agent',
        full_path: 'TaskNexus/tasknexus-client-agent',
        repo_url: 'https://github.com/TaskNexus/tasknexus-client-agent.git',
        web_url: 'https://github.com/TaskNexus/tasknexus-client-agent',
        default_branch: 'main',
        provider: 'github',
      },
    ],
  },
  isFetching: false,
  isError: false,
  refetch: vi.fn(),
}))

export const definePlugin = <T,>(plugin: T): T => plugin

export const buildPluginConfigPath = (pluginId: string, opts?: Record<string, unknown>) =>
  `/plugins/${pluginId}/config?scope=${String(opts?.scope ?? 'project')}`

export const normalizeGitRepoUrlForMatch = (url: string) =>
  url.trim().replace(/\.git$/i, '').toLowerCase()

export const formatParamValueForTextInput = (val: unknown) =>
  val === null || val === undefined ? '' : Array.isArray(val) ? val.join(', ') : String(val)

export const formatDateTime = (value?: string | null) => value || '-'

export const errorMessage = (error: unknown, fallback = 'error') =>
  error instanceof Error ? error.message : fallback

export const toast = { success: vi.fn(), error: vi.fn() }
export const confirm = vi.fn(async () => true)

export const Alert = ({ title, children }: { title?: string; children?: ReactNode }) =>
  createElement('div', { role: 'alert' }, title, children)

export const AuthStatus = ({ title, description }: { title: string; description?: string }) =>
  createElement('div', null, createElement('h1', null, title), description ? createElement('p', null, description) : null)

export const Avatar = ({ name }: { name?: string }) => createElement('span', null, name)
export const Badge = ({ children }: { children?: ReactNode }) => createElement('span', null, children)
export const Button = ({
  children,
  onClick,
  disabled,
}: {
  children?: ReactNode
  onClick?: () => void
  disabled?: boolean
}) => createElement('button', { type: 'button', disabled, onClick }, children)

export const Checkbox = ({
  checked,
  label,
  onChange,
}: {
  checked?: boolean
  label?: string
  onChange?: (val: boolean) => void
}) =>
  createElement(
    'label',
    null,
    createElement('input', {
      type: 'checkbox',
      checked: Boolean(checked),
      onChange: (e: { target: { checked: boolean } }) => onChange?.(e.target.checked),
    }),
    label,
  )

export const ConnectionTestBar = ({ title, description }: { title?: string; description?: string }) =>
  createElement('div', null, title, description)

export const EmptyState = ({ title, description }: { title?: string; description?: string }) =>
  createElement('div', null, title, description)

export const Field = ({ label, children }: { label?: string; children?: ReactNode }) =>
  createElement('div', null, createElement('label', null, label), children)

export const Input = (props: Record<string, unknown>) => createElement('input', props)
export const Textarea = (props: Record<string, unknown>) => createElement('textarea', props)
export const SegmentedControl = ({
  value,
  options,
  onChange,
}: {
  value: string
  options: Array<{ value: string; label: string }>
  onChange: (val: string) => void
}) =>
  createElement(
    'div',
    null,
    options.map((opt) =>
      createElement(
        'button',
        {
          key: opt.value,
          type: 'button',
          'aria-pressed': value === opt.value,
          onClick: () => onChange(opt.value),
        },
        opt.label,
      ),
    ),
  )
export const Loading = () => createElement('div', null, 'loading')
export const MultiSelect = ({ value }: { value: string[] }) =>
  createElement('input', { value: value.join(','), readOnly: true })
export const Panel = ({ children }: { children?: ReactNode }) => createElement('div', null, children)
export const PanelSection = ({ title, children }: { title?: string; children?: ReactNode }) =>
  createElement('section', null, createElement('h3', null, title), children)
export const SaveBar = ({ dirty, label, onSave }: { dirty?: boolean; label?: string; onSave?: () => void }) =>
  dirty ? createElement('button', { type: 'button', onClick: onSave }, label) : null
export const SearchableSelect = ({ value }: { value: string | null }) =>
  createElement('input', { value: value ?? '', readOnly: true })
export const SecretField = ({ label, value }: { label?: string; value: string }) =>
  createElement('div', null, createElement('label', null, label), createElement('input', { value, readOnly: true }))
export const SettingsQueryGuard = ({ children }: { children?: ReactNode }) =>
  createElement(Fragment, null, children)
export const SettingsSection = ({ title, children }: { title?: string; children?: ReactNode }) =>
  createElement('section', null, createElement('h2', null, title), children)
export const TemplateInput = ({ value, placeholder }: { value: string; placeholder?: string }) =>
  createElement('input', { value, placeholder, readOnly: true })
