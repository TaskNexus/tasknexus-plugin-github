import { useState, type KeyboardEvent } from 'react'
import { Badge, Button, Input } from '@tasknexus/plugin-sdk'

export const PR_ACTION_OPTIONS = [
  { value: 'opened', label: '创建 (opened)' },
  { value: 'synchronize', label: '提交更新 (synchronize)' },
  { value: 'merged', label: '合并 (merged)' },
  { value: 'closed', label: '关闭 (closed)' },
  { value: 'reopened', label: '重新打开 (reopened)' },
  { value: 'ready_for_review', label: '转为就绪 (ready_for_review)' },
  { value: 'edited', label: '编辑 (edited)' },
  { value: 'labeled', label: '打标签 (labeled)' },
]

export const WORKFLOW_CONCLUSION_OPTIONS = [
  { value: 'success', label: '成功 (success)' },
  { value: 'failure', label: '失败 (failure)' },
  { value: 'cancelled', label: '已取消 (cancelled)' },
  { value: 'skipped', label: '已跳过 (skipped)' },
  { value: 'timed_out', label: '已超时 (timed_out)' },
  { value: 'action_required', label: '需处理 (action_required)' },
  { value: 'neutral', label: '中性 (neutral)' },
]

export const WORKFLOW_EVENT_OPTIONS = [
  { value: 'push', label: 'push' },
  { value: 'pull_request', label: 'pull_request' },
  { value: 'workflow_dispatch', label: 'workflow_dispatch' },
  { value: 'schedule', label: 'schedule' },
  { value: 'release', label: 'release' },
]

export const RELEASE_ACTION_OPTIONS = [
  { value: 'published', label: '发布 (published)' },
  { value: 'created', label: '创建 (created)' },
  { value: 'edited', label: '编辑 (edited)' },
  { value: 'deleted', label: '删除 (deleted)' },
  { value: 'prereleased', label: '预发布 (prereleased)' },
  { value: 'released', label: '正式发布 (released)' },
]

export function asStringList(value: unknown): string[] {
  if (!Array.isArray(value)) return []
  return value.map((item) => String(item ?? '').trim()).filter(Boolean)
}

export function PatternTagInput({
  value,
  placeholder,
  disabled,
  onChange,
}: {
  value: string[]
  placeholder: string
  disabled: boolean
  onChange: (next: string[]) => void
}) {
  const [draft, setDraft] = useState('')

  const commitDraft = () => {
    const pieces = draft
      .split(',')
      .map((item) => item.trim())
      .filter(Boolean)
    if (pieces.length === 0) return
    const merged = [...value]
    pieces.forEach((piece) => {
      if (!merged.includes(piece)) merged.push(piece)
    })
    onChange(merged)
    setDraft('')
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Enter' || event.key === ',') {
      event.preventDefault()
      commitDraft()
    } else if (event.key === 'Backspace' && !draft && value.length > 0) {
      onChange(value.slice(0, -1))
    }
  }

  return (
    <div className="flex flex-col gap-1.5">
      {value.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {value.map((pattern) => (
            <Badge key={pattern} tone="accent" className="inline-flex items-center gap-1">
              <span>{pattern}</span>
              {!disabled && (
                <button
                  type="button"
                  aria-label={`移除 ${pattern}`}
                  className="inline-flex cursor-pointer items-center text-text-tertiary hover:text-text-destructive"
                  onClick={() => onChange(value.filter((item) => item !== pattern))}
                >
                  <span className="icon-[ri--close-line] size-3" />
                </button>
              )}
            </Badge>
          ))}
        </div>
      )}
      <div className="flex items-center gap-1.5">
        <Input
          size="small"
          disabled={disabled}
          value={draft}
          placeholder={placeholder}
          className="min-w-0 grow"
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={handleKeyDown}
          onBlur={commitDraft}
        />
        {!disabled && draft.trim() && (
          <Button size="small" variant="secondary" onClick={commitDraft}>
            添加
          </Button>
        )}
      </div>
    </div>
  )
}
