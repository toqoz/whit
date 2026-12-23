import { createMemo, createSignal, onCleanup } from 'solid-js'
import type { Source } from './whit-web.js'

/**
 * Declare once in a component. Select an existing source from signals or props.
 * The owner holds only a subscription, never the source or its session.
 * Only the expressions that call the returned accessor run again.
 */
export function observe<T>(select: () => Source<T>): () => T {
  // Reselecting the same source keeps its subscription.
  const source = createMemo(select)
  const changes = createMemo(() => {
    // A source can publish while Solid is computing, e.g. on subscription.
    const [version, publish] = createSignal(0, { ownedWrite: true })
    onCleanup(source().subscribe(() => publish(n => n + 1)))
    return version
  })

  // Subscribe before reading, so nothing published in between is lost.
  return createMemo(() => {
    changes()()
    return source().getSnapshot()
  })
}
