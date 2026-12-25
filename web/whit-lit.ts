import type { ReactiveControllerHost } from 'lit'
import type { Source } from './whit-web.js'

/**
 * Declare once on the host. Select an existing source from reactive properties.
 * A host owns only its subscription, never the source or its session.
 */
export function observe<T>(host: ReactiveControllerHost, select: () => Source<T>) {
  let connected = false
  let active: { source: Source<T>; stop?: () => void } | undefined
  let dirty = false

  function selected() {
    const source = select()
    if (!source) throw new Error('observe must select a source; the selector returned none')
    return source
  }

  function release() {
    const prior = active
    active = undefined
    prior?.stop?.()
  }

  host.addController({
    hostConnected() {
      connected = true
      host.requestUpdate()
    },
    hostDisconnected() {
      connected = false
      release()
    },
    hostUpdate() {
      dirty = false
      if (!connected) return
      const source = selected()
      if (source === active?.source) return
      release()
      if (!connected) return

      // Identify this subscription even if the same source reconnects.
      const binding = { source }
      active = binding
      try {
        const stop = source.subscribe(() => {
          if (active !== binding) return
          dirty = true
          host.requestUpdate()
        })
        // Subscribing can synchronously detach the host.
        if (active === binding) active.stop = stop
        else stop()
      } catch (error) {
        if (active === binding) active = undefined
        throw error
      }
    },
    hostUpdated() {
      // Lit absorbs requestUpdate during render. A late invalidation or a
      // disconnect/reconnect during subscription needs one more update.
      if (!connected) return
      const source = selected()
      if (active?.source !== source && source !== select()) {
        throw new Error('observe must select a stable source')
      }
      if (dirty || active?.source !== source) host.requestUpdate()
    }
  })

  return { get value() { return selected().getSnapshot() } }
}
