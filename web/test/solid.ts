import { createEffect, createMemo, createRoot, createSignal, flush } from 'solid-js'
import { observe } from '../whit-solid.js'
import type { Source } from '../whit-web.js'
import { counter } from './counter.js'

/** Observe in an owner of its own and record every value a reader sees. */
function reader(select: () => Source<number>) {
  const seen: number[] = []
  const dispose = createRoot(dispose => {
    const value = observe(select)
    createEffect(value, next => { seen.push(next) })
    return dispose
  })
  flush()
  return { seen, dispose }
}

export function switching() {
  const [a, b] = [counter(1), counter(2)]
  const [source, select] = createSignal<Source<number>>(a)
  const [unrelated, touch] = createSignal(0)
  const { seen, dispose } = reader(() => { unrelated(); return source() })
  const [original] = a.listeners
  touch(1)
  flush()
  const kept = a.listeners.has(original) && a.listeners.size === 1
  a.publish(3)
  flush()
  select(b)
  flush()
  original()
  a.publish(6)
  b.publish(4)
  b.publish(5)
  flush()
  const counts = [a.listeners.size, b.listeners.size]
  const [last] = b.listeners
  dispose()
  last()
  b.publish(7)
  flush()
  return { seen, kept, counts, disposed: b.listeners.size }
}

export function precision() {
  const a = counter(1)
  const runs = { component: 0, value: 0, parity: 0, local: 0 }
  const dispose = createRoot(dispose => {
    runs.component++
    const value = observe(() => a)
    const parity = createMemo(() => value() % 2)
    const [expanded] = createSignal(false)
    createEffect(value, () => { runs.value++ })
    createEffect(parity, () => { runs.parity++ })
    createEffect(expanded, () => { runs.local++ })
    return dispose
  })
  flush()
  a.publish(3)
  flush()
  a.publish(5)
  flush()
  dispose()
  return runs
}

export function duringSubscription() {
  const a = counter(1)
  const { seen, dispose } = reader(() => ({
    getSnapshot: a.getSnapshot,
    subscribe(notify) {
      const stop = a.subscribe(notify)
      a.publish(2)
      return stop
    }
  }))
  dispose()
  return { seen, listeners: a.listeners.size }
}

export function duringRead() {
  const a = counter(1)
  let first = true
  const seen: number[] = []
  const dispose = createRoot(dispose => {
    const value = observe(() => a)
    createEffect(() => {
      const current = value()
      if (first) {
        first = false
        a.publish(2)
      }
      return current
    }, next => { seen.push(next) })
    return dispose
  })
  flush()
  dispose()
  return seen.at(-1)
}

export function inHandler() {
  const a = counter(1)
  let value!: () => number
  const dispose = createRoot(dispose => {
    value = observe(() => a)
    return dispose
  })
  flush()
  a.publish(2)
  const before = [value(), a.getSnapshot()]
  flush()
  const after = value()
  dispose()
  return { before, after }
}
