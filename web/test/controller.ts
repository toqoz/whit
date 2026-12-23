import { LitElement, html } from 'lit'
import { observe } from '../whit-lit.js'
import type { Source } from '../whit-web.js'

class Counter extends LitElement {
  static override properties = { source: { attribute: false } }
  declare source: Source<number>
  readonly observed = observe(this, () => this.source)
  renders = 0
  afterRead?: () => void
  derived = 0

  protected override willUpdate() {
    this.derived = this.observed.value * 2
  }

  override render() {
    this.renders++
    const value = this.observed.value
    this.afterRead?.()
    return html`${value}`
  }

  async read() {
    while (!(await this.updateComplete)) { /* follow a deferred invalidation */ }
    return this.renderRoot.textContent
  }
}
customElements.define('test-counter', Counter)

function counter(value: number) {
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

export async function reconnect() {
  const a = counter(1)
  const b = counter(2)
  const el = new Counter()
  el.source = a
  document.body.append(el)
  const initial = await el.read()
  const [late] = a.listeners
  el.remove()
  const detached = a.listeners.size
  a.publish(3)
  document.body.append(el)
  const resumed = await el.read()
  late()
  await el.read()
  const renders = el.renders
  el.source = b
  await el.read()
  b.publish(4)
  b.publish(5)
  const final = await el.read()
  const counts = [a.listeners.size, b.listeners.size]
  el.remove()
  return { initial, detached, resumed, renders, final, counts, total: el.renders }
}

export async function initialNotification() {
  const a = counter(1)
  const el = new Counter()
  el.source = {
    getSnapshot: a.getSnapshot,
    subscribe(notify) {
      const stop = a.subscribe(notify)
      a.publish(2)
      return stop
    }
  }
  document.body.append(el)
  const value = await el.read()
  el.remove()
  return [value, el.derived]
}

export async function duringRender() {
  const a = counter(1)
  const el = new Counter()
  el.source = a
  el.afterRead = () => {
    el.afterRead = undefined
    a.publish(2)
  }
  document.body.append(el)
  const value = await el.read()
  el.remove()
  return value
}

export async function duringSubscription() {
  const a = counter(1)
  const el = new Counter()
  const subscribe = a.subscribe
  let first = true
  a.subscribe = notify => {
    const stop = subscribe(notify)
    if (first) {
      first = false
      el.remove()
      document.body.append(el)
    }
    a.publish(2)
    return stop
  }
  el.source = a
  document.body.append(el)
  await el.read()
  a.publish(3)
  const value = await el.read()
  const count = a.listeners.size
  el.remove()
  return [value, count, a.listeners.size]
}

export async function duringRelease(remove: boolean) {
  const [a, b, c] = [counter(1), counter(2), counter(3)]
  const el = new Counter()
  el.source = {
    getSnapshot: a.getSnapshot,
    subscribe(notify) {
      const stop = a.subscribe(notify)
      return () => {
        stop()
        if (remove) el.remove()
        else el.source = c
      }
    }
  }
  document.body.append(el)
  await el.read()
  el.source = b
  await el.read()
  c.publish(4)
  const value = await el.read()
  const counts = [a.listeners.size, b.listeners.size, c.listeners.size]
  el.remove()
  return { value, counts }
}
