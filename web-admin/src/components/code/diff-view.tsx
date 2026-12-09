import { json } from '@codemirror/lang-json'
import { MergeView, unifiedMergeView } from '@codemirror/merge'
import { EditorState, type Extension } from '@codemirror/state'
import { EditorView, lineNumbers } from '@codemirror/view'
import { useEffect, useRef } from 'react'

import { useTheme } from '@/hooks/use-theme'
import { cn } from '@/lib/utils'

import { readOnlyExtensions } from './code-view'
import { editorTheme } from './theme'

interface DiffViewProps {
  before: string
  after: string
  beforeLabel: string
  afterLabel: string
  /** Side by side, or one column with removed lines above added ones. */
  layout: 'split' | 'unified'
  className?: string
}

const COLLAPSE = { margin: 3, minSize: 6 }

/** A read-only JSON diff. Long unchanged stretches are collapsed; click one to expand it. */
export function DiffView({ before, after, beforeLabel, afterLabel, layout, className }: DiffViewProps) {
  const host = useRef<HTMLDivElement>(null)
  const dark = useTheme().resolved === 'dark'

  useEffect(() => {
    const parent = host.current
    if (!parent) return

    const shared = (label: string): Extension => [
      lineNumbers(),
      json(),
      EditorView.lineWrapping,
      readOnlyExtensions(label),
      editorTheme(dark),
    ]

    if (layout === 'split') {
      const merge = new MergeView({
        parent,
        a: { doc: before, extensions: shared(beforeLabel) },
        b: { doc: after, extensions: shared(afterLabel) },
        highlightChanges: true,
        gutter: true,
        collapseUnchanged: COLLAPSE,
      })
      return () => merge.destroy()
    }

    const unified = new EditorView({
      parent,
      state: EditorState.create({
        doc: after,
        extensions: [
          shared(`${beforeLabel} compared with ${afterLabel}`),
          unifiedMergeView({
            original: before,
            mergeControls: false,
            highlightChanges: true,
            gutter: true,
            collapseUnchanged: COLLAPSE,
          }),
        ],
      }),
    })
    return () => unified.destroy()
  }, [before, after, beforeLabel, afterLabel, layout, dark])

  return <div ref={host} className={cn('min-h-0 overflow-auto', className)} />
}
