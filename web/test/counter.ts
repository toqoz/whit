/** A source that also exposes its live listeners. */
export function counter(value: number) {
  const listeners = new Set<() => void>()
  return {
    listeners,
    getSnapshot: () => value,
    subscribe(notify: () => void) {
      listeners.add(notify)
      return () => { listeners.delete(notify) }
    },
    publish(next: number) {
      value = next
      for (const notify of listeners) notify()
    }
  }
}
