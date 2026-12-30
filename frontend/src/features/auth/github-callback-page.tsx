import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate, useSearchParams } from 'react-router'
import { AuthStatus, errorMessage } from '@tasknexus/plugin-sdk'
import { GITHUB_OAUTH_STATE_KEY } from '@/features/personal/github-bindings-card'
import { githubApi } from '@/service/github'

type BindState =
  | { status: 'loading' }
  | { status: 'success' }
  | { status: 'error'; message: string }

function initialState(
  params: URLSearchParams,
  missingParams: string,
  stateMismatch: string,
): BindState {
  const providerError = params.get('error_description') || params.get('error')
  if (providerError) return { status: 'error', message: providerError }
  const code = params.get('code')
  const state = params.get('state')
  if (!code || !state) return { status: 'error', message: missingParams }
  const expectedState = sessionStorage.getItem(GITHUB_OAUTH_STATE_KEY)
  if (expectedState && expectedState !== state) return { status: 'error', message: stateMismatch }
  return { status: 'loading' }
}

export function GitHubCallbackPage() {
  const { t } = useTranslation('github')
  const navigate = useNavigate()
  const [params] = useSearchParams()
  const [bindState, setBindState] = useState<BindState>(() =>
    initialState(params, t('callback.missingParams'), t('callback.stateMismatch')),
  )
  const started = useRef(false)

  useEffect(() => {
    if (bindState.status === 'error') sessionStorage.removeItem(GITHUB_OAUTH_STATE_KEY)
    if (bindState.status !== 'loading' || started.current) return
    started.current = true
    githubApi
      .bind({ code: params.get('code') || '', state: params.get('state') || '' })
      .then(
        () => {
          setBindState({ status: 'success' })
          window.setTimeout(
            () => navigate('/?settings=integrations&github=bound', { replace: true }),
            600,
          )
        },
        (error) =>
          setBindState({
            status: 'error',
            message: errorMessage(error, t('callback.failed')),
          }),
      )
      .finally(() => sessionStorage.removeItem(GITHUB_OAUTH_STATE_KEY))
  }, [bindState.status, navigate, params, t])

  if (bindState.status === 'error') {
    return (
      <AuthStatus
        tone="error"
        title={t('callback.failedTitle')}
        description={bindState.message}
        action={{ label: t('callback.backToSettings'), to: '/?settings=integrations' }}
      />
    )
  }

  if (bindState.status === 'success') {
    return <AuthStatus tone="success" title={t('callback.successTitle')} />
  }

  return <AuthStatus tone="loading" title={t('callback.loading')} />
}
