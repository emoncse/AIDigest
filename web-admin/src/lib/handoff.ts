// A channel key travelling from the dialog that reveals it to the playground.
//
// The key is shown exactly once, and "try it now" is the natural next step.
// It is carried here, in a module variable, rather than in the URL or in
// router state: both of those end up in the browser's session history, and a
// key must never be written anywhere that outlives the page.

interface PlaygroundKey {
  channelId: string
  key: string
}

let pending: PlaygroundKey | null = null

export function handOffKey(channelId: string, key: string): void {
  pending = { channelId, key }
}

/** Returns the key that was handed off, once; later calls get nothing. */
export function takeHandedOffKey(): PlaygroundKey | null {
  const value = pending
  pending = null
  return value
}
