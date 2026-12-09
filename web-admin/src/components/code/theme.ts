import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { EditorState, type Extension } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { tags } from '@lezer/highlight'

// Every colour below is one of the page's custom properties, so an editor
// repaints with the rest of the dashboard the moment the theme flips. The
// `dark` flag only tells CodeMirror which of its own defaults to fall back on
// for the few things not styled here.

const highlight = HighlightStyle.define([
  { tag: [tags.propertyName, tags.definition(tags.propertyName)], color: 'var(--syntax-property)' },
  { tag: [tags.string, tags.special(tags.string)], color: 'var(--syntax-string)' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: 'var(--syntax-number)' },
  { tag: [tags.keyword, tags.operatorKeyword], color: 'var(--syntax-keyword)' },
  { tag: tags.heading, color: 'var(--foreground)', fontWeight: '600' },
  { tag: tags.strong, fontWeight: '600' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.strikethrough, textDecoration: 'line-through' },
  { tag: [tags.link, tags.url], color: 'var(--brand)' },
  { tag: tags.monospace, color: 'var(--syntax-tag)' },
  { tag: tags.quote, color: 'var(--muted-foreground)', fontStyle: 'italic' },
  {
    tag: [tags.comment, tags.meta, tags.processingInstruction, tags.contentSeparator],
    color: 'var(--muted-foreground)',
  },
  { tag: [tags.punctuation, tags.separator, tags.bracket], color: 'var(--muted-foreground)' },
  { tag: tags.invalid, color: 'var(--status-critical-ink)' },
])

const SELECTION = 'color-mix(in oklch, var(--brand-fill) 32%, transparent)'
const FAINT = 'color-mix(in oklch, var(--foreground) 5%, transparent)'

function chrome(dark: boolean): Extension {
  return EditorView.theme(
    {
      '&': { color: 'var(--foreground)', backgroundColor: 'transparent', fontSize: '0.8125rem' },
      '&.cm-focused': { outline: 'none' },
      '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.6', overflowX: 'auto' },
      '.cm-content': { caretColor: 'var(--foreground)', padding: '0.625rem 0' },
      '.cm-line': { padding: '0 0.875rem 0 0.5rem' },
      '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--foreground)' },
      '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection':
        { backgroundColor: SELECTION },
      '.cm-activeLine': { backgroundColor: FAINT },
      '.cm-gutters': {
        backgroundColor: 'transparent',
        color: 'color-mix(in oklch, var(--muted-foreground) 75%, transparent)',
        border: 'none',
      },
      '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--foreground)' },
      '.cm-lineNumbers .cm-gutterElement': { padding: '0 0.375rem 0 0.75rem', minWidth: '2.5rem' },
      '.cm-foldGutter .cm-gutterElement': { padding: '0 0.125rem', cursor: 'pointer', textAlign: 'center' },
      '.cm-foldGutter .cm-gutterElement:hover': { color: 'var(--foreground)' },
      '.cm-foldPlaceholder': {
        backgroundColor: 'var(--muted)',
        border: 'none',
        color: 'var(--muted-foreground)',
        padding: '0 0.375rem',
        margin: '0 0.125rem',
        borderRadius: '0.25rem',
      },
      '.cm-placeholder': { color: 'var(--muted-foreground)' },
      '.cm-matchingBracket, &.cm-focused .cm-matchingBracket': {
        backgroundColor: 'color-mix(in oklch, var(--brand-fill) 22%, transparent)',
        outline: 'none',
      },

      // The search panel (Ctrl/Cmd+F), dressed like the rest of the forms.
      '.cm-panels': { backgroundColor: 'var(--popover)', color: 'var(--foreground)', fontFamily: 'var(--sans)' },
      '.cm-panels.cm-panels-top': { borderBottom: '1px solid var(--border)' },
      '.cm-panels.cm-panels-bottom': { borderTop: '1px solid var(--border)' },
      '.cm-panel.cm-search': {
        display: 'flex',
        flexWrap: 'wrap',
        alignItems: 'center',
        gap: '0.375rem',
        padding: '0.5rem 2rem 0.5rem 0.625rem',
        fontSize: '0.75rem',
      },
      '.cm-panel.cm-search br': { display: 'none' },
      '.cm-panel.cm-search label': {
        display: 'inline-flex',
        alignItems: 'center',
        gap: '0.25rem',
        color: 'var(--muted-foreground)',
        fontSize: '0.75rem',
      },
      '.cm-panel.cm-search [name=close]': {
        position: 'absolute',
        top: '0.375rem',
        right: '0.5rem',
        padding: '0 0.25rem',
        fontSize: '1rem',
        lineHeight: '1.25rem',
        color: 'var(--muted-foreground)',
        cursor: 'pointer',
      },
      '.cm-textfield': {
        height: '1.75rem',
        margin: '0',
        padding: '0 0.5rem',
        fontSize: '0.75rem',
        fontFamily: 'var(--mono)',
        color: 'var(--foreground)',
        backgroundColor: 'transparent',
        border: '1px solid var(--input)',
        borderRadius: '0.375rem',
      },
      '.cm-textfield:focus-visible': { outline: '2px solid var(--ring)', outlineOffset: '-1px' },
      '.cm-button': {
        height: '1.75rem',
        margin: '0',
        padding: '0 0.5rem',
        fontSize: '0.75rem',
        color: 'var(--foreground)',
        background: 'var(--secondary)',
        border: '1px solid var(--border)',
        borderRadius: '0.375rem',
        cursor: 'pointer',
      },
      '.cm-button:hover': { background: 'var(--accent)' },
      '.cm-button:focus-visible': { outline: '2px solid var(--ring)', outlineOffset: '1px' },
      '.cm-searchMatch': {
        backgroundColor: 'color-mix(in oklch, var(--status-warning) 30%, transparent)',
        borderRadius: '2px',
      },
      '.cm-searchMatch.cm-searchMatch-selected': {
        backgroundColor: 'color-mix(in oklch, var(--status-warning) 60%, transparent)',
      },
      '.cm-selectionMatch': { backgroundColor: FAINT },
      '.cm-tooltip': {
        backgroundColor: 'var(--popover)',
        color: 'var(--popover-foreground)',
        border: '1px solid var(--border)',
        borderRadius: '0.375rem',
      },

      // Diff colours (the merge view's own are tuned for a white page).
      '&.cm-merge-a .cm-changedLine, .cm-deletedChunk': { backgroundColor: 'var(--code-removed)' },
      '&.cm-merge-b .cm-changedLine, .cm-inlineChangedLine': { backgroundColor: 'var(--code-added)' },
      '&.cm-merge-a .cm-changedText, .cm-deletedChunk .cm-deletedText': {
        background: 'var(--code-removed-strong)',
        borderRadius: '2px',
      },
      '&.cm-merge-b .cm-changedText': { background: 'var(--code-added-strong)', borderRadius: '2px' },
      '&.cm-merge-b .cm-deletedText': { background: 'var(--code-removed-strong)' },
      '.cm-deletedChunk': { paddingLeft: '0.5rem' },
      '.cm-changeGutter': { width: '3px', paddingLeft: '0' },
      '&.cm-merge-a .cm-changedLineGutter, .cm-deletedLineGutter': { background: 'var(--status-critical)' },
      '&.cm-merge-b .cm-changedLineGutter': { background: 'var(--status-good)' },
      '.cm-collapsedLines': {
        padding: '0.25rem 0.75rem',
        color: 'var(--muted-foreground)',
        background: 'var(--muted)',
        fontFamily: 'var(--sans)',
        fontSize: '0.75rem',
        cursor: 'pointer',
      },
      '.cm-collapsedLines:hover': { color: 'var(--foreground)' },
      '.cm-collapsedLines:before, .cm-collapsedLines:after': { content: '"⋯"' },
    },
    { dark },
  )
}

// The search panel's own labels are all lower case; these match the rest of the dashboard.
const phrases = EditorState.phrases.of({
  next: 'Next',
  previous: 'Previous',
  all: 'Select all',
  'match case': 'Match case',
  regexp: 'Regular expression',
  'by word': 'Whole word',
  replace: 'Replace',
  'replace all': 'Replace all',
  close: 'Close search',
})

/** The dashboard's editor look: surface colours, syntax colours, diff colours and wording. */
export function editorTheme(dark: boolean): Extension {
  return [chrome(dark), syntaxHighlighting(highlight), phrases]
}
