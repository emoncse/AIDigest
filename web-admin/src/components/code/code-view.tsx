import { json } from '@codemirror/lang-json'
import { codeFolding, foldGutter, foldKeymap } from '@codemirror/language'
import { highlightSelectionMatches, search, searchKeymap } from '@codemirror/search'
import { Compartment, EditorState, type Extension } from '@codemirror/state'
import { drawSelection, EditorView, keymap, lineNumbers } from '@codemirror/view'
import { useEffect, useRef } from 'react'

import { useTheme } from '@/hooks/use-theme'
import { cn } from '@/lib/utils'

import { editorTheme } from './theme'

function foldMarker(open: boolean): HTMLElement {
  const marker = document.createElement('span')
  marker.textContent = open ? '▾' : '▸'
  marker.title = open ? 'Fold' : 'Unfold'
  return marker
}

/** Extensions shared by every read-only viewer: selectable, searchable, focusable, not editable. */
export function readOnlyExtensions(label: string): Extension {
  return [
    EditorState.readOnly.of(true),
    EditorView.editable.of(false),
    // Not editable, but still reachable: with focus inside, the arrow keys
    // scroll, text can be selected, and Ctrl/Cmd+F searches.
    EditorView.contentAttributes.of({ tabindex: '0', role: 'textbox', 'aria-readonly': 'true', 'aria-label': label }),
    drawSelection(),
    search({ top: true }),
    highlightSelectionMatches(),
    keymap.of([...searchKeymap, ...foldKeymap]),
  ]
}

interface CodeViewProps {
  /** The text to show. */
  text: string
  /** Names the viewer for assistive technology: "Request body". */
  label: string
  language?: 'json' | 'text'
  wrap?: boolean
  className?: string
}

/** Read-only code: JSON gets highlighting and a fold gutter, anything else is shown as plain text. */
export function CodeView({ text, label, language = 'json', wrap = true, className }: CodeViewProps) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const theme = useRef(new Compartment())
  const dark = useTheme().resolved === 'dark'
  const darkAtMount = useRef(dark)

  useEffect(() => {
    const parent = host.current
    if (!parent) return
    const editor = new EditorView({
      parent,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers(),
          language === 'json' ? [json(), codeFolding(), foldGutter({ markerDOM: foldMarker })] : [],
          wrap ? EditorView.lineWrapping : [],
          readOnlyExtensions(label),
          theme.current.of(editorTheme(darkAtMount.current)),
          EditorView.theme({ '&': { height: '100%' }, '.cm-scroller': { overflow: 'auto' } }),
        ],
      }),
    })
    view.current = editor
    return () => {
      editor.destroy()
      view.current = null
    }
    // A new document is a new viewer: folds and scroll position start over.
  }, [text, label, language, wrap])

  useEffect(() => {
    view.current?.dispatch({ effects: theme.current.reconfigure(editorTheme(dark)) })
  }, [dark])

  return <div ref={host} className={cn('min-h-0 overflow-hidden', className)} />
}
