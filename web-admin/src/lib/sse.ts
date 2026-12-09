// A Server-Sent Events reader over `fetch`.
//
// `EventSource` cannot send a POST body or report an HTTP status, and the
// dashboard needs both: the playground streams the answer to a POST, and the
// live feed has to tell "session expired" from "connection dropped".

export interface SseEvent {
  /** The `event:` field; `message` when the stream does not name one. */
  event: string
  /** All `data:` lines of the event, joined with newlines. */
  data: string
}

/** Incremental parser: feed it decoded text as it arrives, collect whole events. */
export class SseParser {
  private buffer = ''
  private event = ''
  private data: string[] = []

  feed(chunk: string): SseEvent[] {
    this.buffer += chunk
    const events: SseEvent[] = []

    for (;;) {
      const end = this.lineEnd()
      if (end === null) break
      const line = this.buffer.slice(0, end.index)
      this.buffer = this.buffer.slice(end.index + end.length)

      if (line === '') {
        // A blank line dispatches whatever has accumulated.
        if (this.data.length > 0) events.push({ event: this.event || 'message', data: this.data.join('\n') })
        this.event = ''
        this.data = []
      } else if (!line.startsWith(':')) {
        const colon = line.indexOf(':')
        const field = colon === -1 ? line : line.slice(0, colon)
        let value = colon === -1 ? '' : line.slice(colon + 1)
        if (value.startsWith(' ')) value = value.slice(1)
        if (field === 'data') this.data.push(value)
        else if (field === 'event') this.event = value
        // `id` and `retry` are not used by the gateway; comments (":") are keep-alives.
      }
    }
    return events
  }

  /** Where the next complete line ends: LF, CRLF or a lone CR. */
  private lineEnd(): { index: number; length: number } | null {
    for (let index = 0; index < this.buffer.length; index++) {
      const char = this.buffer.charCodeAt(index)
      if (char === 10) return { index, length: 1 }
      if (char === 13) {
        // A CR at the very end may be the first half of a CRLF still in transit.
        if (index + 1 === this.buffer.length) return null
        return { index, length: this.buffer.charCodeAt(index + 1) === 10 ? 2 : 1 }
      }
    }
    return null
  }
}

/** Yields the events of a streamed response body until it ends. */
export async function* readSse(body: ReadableStream<Uint8Array>): AsyncGenerator<SseEvent, void, undefined> {
  const reader = body.getReader()
  const decoder = new TextDecoder()
  const parser = new SseParser()
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      for (const event of parser.feed(decoder.decode(value, { stream: true }))) yield event
    }
    // A final event without its closing blank line is incomplete by the
    // specification and is dropped, as browsers do.
  } finally {
    reader.releaseLock()
  }
}
