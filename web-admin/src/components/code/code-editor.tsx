import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { markdown } from '@codemirror/lang-markdown'
import { highlightSelectionMatches, search, searchKeymap } from '@codemirror/search'
import { Compartment, EditorState } from '@codemirror/state'
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  placeholder as placeholderText,
} from '@codemirror/view'
import { useEffect, useRef } from 'react'

import { useTheme } from '@/hooks/use-theme'
import { cn } from '@/lib/utils'

import { editorTheme } from './theme'

interface CodeEditorProps {
  value: string
  onChange: (value: string) => void
  /** The id of the element that labels the editor. */
  labelledBy?: string
  describedBy?: string
  placeholder?: string
  invalid?: boolean
  className?: string
}

/**
 * A monospace prose editor: Markdown highlighting, line numbers, soft
 * wrapping, undo history and in-editor search (Ctrl/Cmd+F).
 *
 * Tab is deliberately left alone, so it moves focus to the next control
 * instead of trapping keyboard users inside the editor.
 */
export function CodeEditor({
  value,
  onChange,
  labelledBy,
  describedBy,
  placeholder,
  invalid = false,
  className,
}: CodeEditorProps) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const theme = useRef(new Compartment())
  // The text the editor itself last reported, to tell an outside change
  // (a reset, a loaded channel) from the echo of its own edit.
  const reported = useRef(value)
  const listener = useRef(onChange)
  useEffect(() => {
    listener.current = onChange
  }, [onChange])

  const dark = useTheme().resolved === 'dark'
  const initial = useRef({ value, dark, placeholder, labelledBy, describedBy })

  useEffect(() => {
    const parent = host.current
    if (!parent) return
    const start = initial.current
    const attributes: Record<string, string> = { 'aria-multiline': 'true' }
    if (start.labelledBy) attributes['aria-labelledby'] = start.labelledBy
    if (start.describedBy) attributes['aria-describedby'] = start.describedBy

    const editor = new EditorView({
      parent,
      state: EditorState.create({
        doc: start.value,
        extensions: [
          lineNumbers(),
          highlightActiveLine(),
          highlightActiveLineGutter(),
          drawSelection(),
          history(),
          markdown(),
          search({ top: true }),
          highlightSelectionMatches(),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of(attributes),
          start.placeholder ? placeholderText(start.placeholder) : [],
          keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap]),
          theme.current.of(editorTheme(start.dark)),
          EditorView.theme({
            '&': { maxHeight: '32rem' },
            '.cm-content, .cm-gutter': { minHeight: '13rem' },
          }),
          EditorView.updateListener.of((update) => {
            if (!update.docChanged) return
            const text = update.state.doc.toString()
            reported.current = text
            listener.current(text)
          }),
        ],
      }),
    })
    view.current = editor
    return () => {
      editor.destroy()
      view.current = null
    }
  }, [])

  useEffect(() => {
    const editor = view.current
    if (!editor || value === reported.current) return
    reported.current = value
    editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value } })
  }, [value])

  useEffect(() => {
    view.current?.dispatch({ effects: theme.current.reconfigure(editorTheme(dark)) })
  }, [dark])

  return (
    <div
      ref={host}
      data-invalid={invalid || undefined}
      className={cn(
        'overflow-hidden rounded-lg border border-input bg-transparent transition-colors focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50 data-invalid:border-destructive data-invalid:ring-3 data-invalid:ring-destructive/20 dark:bg-input/30',
        className,
      )}
    />
  )
}
