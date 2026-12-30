import { buildPluginConfigPath, definePlugin } from '@tasknexus/plugin-sdk'
import { GitHubCallbackPage } from '@/features/auth/github-callback-page'
import {
  GitHubProjectIdInput,
  GitHubRepositoriesInput,
  GitHubRepositoryUrlInput,
} from '@/features/param-control/github-repository-inputs'
import { GitHubBindingsCard } from '@/features/personal/github-bindings-card'
import { ProjectGitHubSettingsPanel } from '@/features/settings/project-github-settings'
import { GITHUB_WORKFLOW_TRIGGERS } from '@/features/triggers/github-trigger-definitions'
import { githubLocale, githubSettingsLocale } from '@/locales'
import { githubApi, githubKeys } from '@/service/github'
import './style.css'

const githubPlugin = definePlugin({
  id: 'github',
  version: __TASKNEXUS_PLUGIN_VERSION__,
  publicRoutes: [
    {
      path: 'auth/github/callback',
      handle: { name: 'github-callback' },
      element: <GitHubCallbackPage />,
    },
  ],
  settings: {
    project: [
      {
        key: 'oauth',
        labelKey: 'nav.project',
        titleKey: 'projectTitle',
        descriptionKey: 'projectDescription',
        namespace: 'githubSettings',
        icon: 'icon-[ri--github-line]',
        group: 'integration',
        wide: true,
        component: ProjectGitHubSettingsPanel,
      },
    ],
  },
  personalIntegrations: [
    {
      key: 'github',
      component: GitHubBindingsCard,
    },
  ],
  paramControls: [
    {
      type: 'github_project',
      labelKey: 'paramControl.projectLabel',
      namespace: 'github',
      supportedValueTypes: ['int'],
      multiValue: false,
      inputComponent: GitHubProjectIdInput,
    },
    {
      type: 'github_repository',
      labelKey: 'paramControl.repositoryLabel',
      namespace: 'github',
      supportedValueTypes: ['string'],
      multiValue: false,
      inputComponent: GitHubRepositoryUrlInput,
    },
    {
      type: 'github_repositories',
      labelKey: 'paramControl.repositoriesLabel',
      namespace: 'github',
      supportedValueTypes: ['string'],
      multiValue: true,
      inputComponent: GitHubRepositoriesInput,
    },
  ],
  workflowTriggers: GITHUB_WORKFLOW_TRIGGERS,
  thirdPartyAccounts: [
    {
      key: 'github',
      labelKey: 'account.label',
      namespace: 'github',
      icon: 'icon-[ri--github-line]',
      statusQueryKey: (projectId) => githubKeys.status(projectId),
      fetchBindingStatus: async (projectId) => {
        if (!projectId) return { bound: false, configured: false }
        const status = await githubApi.status(projectId)
        return {
          bound: status.bound === true,
          configured: status.configured !== false,
        }
      },
      configurePath: (projectId) =>
        buildPluginConfigPath('github', {
          scope: 'project',
          section: 'oauth',
          projectId,
        }),
    },
  ],
  locales: {
    zh: {
      github: githubLocale.zh,
      githubSettings: githubSettingsLocale.zh,
    },
    en: {
      github: githubLocale.en,
      githubSettings: githubSettingsLocale.en,
    },
  },
})

export default githubPlugin
