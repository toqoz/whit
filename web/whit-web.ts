/** Read the last complete local snapshot. A read never opens a subscription. */
export interface Source<T> {
  /** Return the same immutable value until the next publication. */
  getSnapshot(): T
  /** Invalidate the reader after publication. Each call owns its own release. */
  subscribe(changed: () => void): () => void
}

/**
 * Merge complete replies and notifications from one Rust instance.
 * Start a new source when its sequence restarts. Only the owner calls accept.
 */
export function snapshotSource<T>(initial: T, sequence: (snapshot: T) => bigint) {
  let value = initial
  let latest = sequence(initial)
  const changes = new EventTarget()
  const source: Source<T> = {
    getSnapshot: () => value,
    subscribe(changed) {
      const notify = () => changed()
      changes.addEventListener('change', notify)
      return () => changes.removeEventListener('change', notify)
    }
  }

  let notifying = false
  function accept(next: T) {
    const order = sequence(next)
    if (order <= latest) return
    latest = order
    value = next

    // A listener can submit another reply. Finish this pass before waking
    // readers again, skipping any intermediate versions.
    if (notifying) return
    notifying = true
    try {
      let sent
      do {
        sent = latest
        changes.dispatchEvent(new Event('change'))
      } while (sent !== latest)
    } finally {
      notifying = false
    }
  }

  return { source, accept }
}
