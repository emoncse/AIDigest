// Reading chat payloads in the shapes the vendors use. Pure functions: the
// playground and the audit log both need them.

import { readStoredBody } from '@/components/code/json'

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : null
}

/** The text of a message's `content`, which is a string or a list of typed parts. */
export function contentText(content: unknown): string {
  if (typeof content === 'string') return content
  if (!Array.isArray(content)) return ''
  return content
    .map((part) => {
      const fields = record(part)
      return fields && typeof fields.text === 'string' ? fields.text : ''
    })
    .join('')
}

/**
 * The system prompt as the provider received it, read out of the upstream
 * request body in whichever vendor's shape that is. This is the direct proof
 * of what injection did: the channel prompt and the client's, already merged.
 */
export function upstreamSystem(stored: unknown): string | null {
  const body = readStoredBody(stored)
  if (body.kind !== 'stored') return null
  const root = record(body.value)
  if (!root) return null

  // Anthropic: a top-level `system`, a string or a list of text blocks.
  if ('system' in root) return contentText(root.system) || null
  // Gemini: `systemInstruction.parts[].text`.
  const instruction = record(root.systemInstruction ?? root.system_instruction)
  if (instruction) return contentText(instruction.parts) || null
  // OpenAI and everything compatible with it: system messages in the conversation.
  if (Array.isArray(root.messages)) {
    const texts = root.messages
      .map(record)
      .filter((message) => message?.role === 'system' || message?.role === 'developer')
      .map((message) => contentText(message?.content))
      .filter((text) => text !== '')
    return texts.length > 0 ? texts.join('\n\n') : null
  }
  return null
}
