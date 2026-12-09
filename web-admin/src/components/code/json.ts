// Payloads are stored as `jsonb`, which keeps no key order: PostgreSQL hands
// objects back sorted by key length. That puts `id` before `model` before
// `messages` by accident and `content` before `role` always, which is not how
// anyone reads a chat request. These helpers put keys back in the order the
// vendors' own documentation uses, and leave unknown keys alphabetical.

const KEY_ORDER = [
  'id',
  'object',
  'type',
  'created',
  'model',
  'role',
  'name',
  'system',
  'systemInstruction',
  'system_instruction',
  'messages',
  'contents',
  'content',
  'parts',
  'text',
  'tool_calls',
  'tool_call_id',
  'function',
  'description',
  'parameters',
  'arguments',
  'input',
  'index',
  'message',
  'delta',
  'finish_reason',
  'stop_reason',
  'finishReason',
  'choices',
  'candidates',
  'stream',
  'stream_options',
  'temperature',
  'top_p',
  'top_k',
  'max_tokens',
  'max_completion_tokens',
  'stop',
  'stop_sequences',
  'tools',
  'tool_choice',
  'parallel_tool_calls',
  'response_format',
  'generationConfig',
  'safetySettings',
  'user',
  'metadata',
  'usage',
  'usageMetadata',
  'prompt_tokens',
  'completion_tokens',
  'total_tokens',
  'input_tokens',
  'output_tokens',
  'error',
  'code',
  'param',
] as const

const RANK = new Map<string, number>(KEY_ORDER.map((key, index) => [key, index]))

function compareKeys(left: string, right: string): number {
  const leftRank = RANK.get(left)
  const rightRank = RANK.get(right)
  if (leftRank !== undefined && rightRank !== undefined) return leftRank - rightRank
  if (leftRank !== undefined) return -1
  if (rightRank !== undefined) return 1
  return left < right ? -1 : left > right ? 1 : 0
}

/** A copy of `value` with every object's keys in reading order. */
export function orderKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(orderKeys)
  if (value !== null && typeof value === 'object') {
    const source = value as Record<string, unknown>
    const ordered: Record<string, unknown> = {}
    for (const key of Object.keys(source).sort(compareKeys)) ordered[key] = orderKeys(source[key])
    return ordered
  }
  return value
}

/** Indented JSON with keys in reading order. */
export function prettyJson(value: unknown): string {
  return JSON.stringify(orderKeys(value), null, 2) ?? ''
}

/**
 * What the audit log stored in place of a body it could not keep as it was.
 * `stored`: the body itself. `truncated`: it was over the size limit and only
 * a prefix was kept. `invalid`: it was not JSON, kept as text. `absent`: there
 * was no body (the request never got that far).
 */
export type StoredBody =
  | { kind: 'stored'; value: unknown }
  | { kind: 'truncated'; bytes: number; preview: string }
  | { kind: 'invalid'; raw: string }
  | { kind: 'absent' }

export function readStoredBody(body: unknown): StoredBody {
  if (body === null || body === undefined) return { kind: 'absent' }
  if (typeof body === 'object' && !Array.isArray(body)) {
    const envelope = body as Record<string, unknown>
    if (envelope._truncated === true) {
      return {
        kind: 'truncated',
        bytes: typeof envelope._bytes === 'number' ? envelope._bytes : 0,
        preview: typeof envelope._preview === 'string' ? envelope._preview : '',
      }
    }
    if (envelope._invalid_json === true) {
      return { kind: 'invalid', raw: typeof envelope._raw === 'string' ? envelope._raw : '' }
    }
  }
  return { kind: 'stored', value: body }
}
