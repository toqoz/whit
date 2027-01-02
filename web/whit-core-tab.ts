import {
  PROTOCOL, instanceLock, tabLock, workerName, type CoreMessage, type TabMessage
} from './whit-core-protocol.js'
import { snapshotSource, type Source } from './whit-web.js'

/** One way to reach a core. `address` is set when another tab can reach the same one. */
export interface Link {
  port: MessagePort
  address?: string
  close(): void
}

/** Where this tab's core runs. */
export interface CoreHost {
  /** Open a port to the core, at `address` if given. `steal` asks for a new core that takes the account. */
  open(to: { address?: string; steal?: boolean }): Link
}

/** One core for every tab. `create` passes the name on: `name => new SharedWorker(url, { name, type: 'module' })`. */
export function sharedWorkerHost(account: string, create: (name: string) => SharedWorker): CoreHost {
  return {
    open({ address, steal }) {
      const name = address ?? workerName(account, steal ? crypto.randomUUID() : undefined)
      const { port } = create(name)
      return { port, address: name, close: () => port.close() }
    }
  }
}

/**
 * A core of this tab's own, for a browser without SharedWorker. The first tab
 * holds the account and a later one is told so. Use one host per tab.
 */
export function workerHost(account: string, create: (name: string) => Worker): CoreHost {
  let worker: Worker | undefined
  return {
    open({ steal }) {
      worker?.terminate()
      const created = worker = create(workerName(account, steal ? crypto.randomUUID() : undefined))
      const { port1, port2 } = new MessageChannel()
      created.postMessage(null, [port2])
      return { port: port1, close: () => created.terminate() }
    }
  }
}

export interface CoreStatus {
  /**
   * `connecting`: no core has answered yet. Sources keep their last values.
   * `active`: the core reads and writes.
   * `elsewhere`: another tab's core holds the account. Say so on the page.
   * `outdated`: a newer build holds the account. Ask for a reload.
   * `failed`: the core could not open its storage.
   * `closed`: this tab closed the connection.
   */
  state: 'connecting' | 'active' | 'elsewhere' | 'outdated' | 'failed' | 'closed'
  /** Sources show stored values, and commands are refused. */
  readOnly: boolean
  /** The generation of the active core, or 0. */
  generation: number
}

/** Why a command was not accepted. Nothing was applied unless `applied` is undefined. */
export class CoreError extends Error {
  reason: 'rejected' | 'elsewhere' | 'outdated' | 'failed' | 'closed'
  applied: false | undefined
  constructor(reason: CoreError['reason'], message: string, applied: false | undefined) {
    super(message)
    this.name = 'CoreError'
    this.reason = reason
    this.applied = applied
  }
}

export interface TabOptions {
  account: string
  host: CoreHost
  /** How long a core may take to answer a connection or a check, in ms. */
  timeout?: number
  locks?: LockManager
}

export interface Tab {
  status: Source<CoreStatus>
  /**
   * The core's value for a query, and `initial` until the first arrives. The
   * core is asked only while the source has a listener. Keep the source for
   * as long as the view shows the query.
   */
  source<T>(query: unknown, initial: T): Source<T>
  /**
   * Resolve once the change is durable. The command is sent again with the
   * same `opId` if the core is replaced first, and is applied once.
   */
  send<R>(command: unknown, opId?: string): Promise<R>
  close(): void
}

function cell<T>(initial: T) {
  const inner = snapshotSource({ order: 0n, value: initial }, s => s.order)
  const source: Source<T> = {
    getSnapshot: () => inner.source.getSnapshot().value,
    subscribe: inner.source.subscribe
  }
  return { source, accept: (order: bigint, value: T) => inner.accept({ order, value }) }
}

interface Pending {
  command: unknown
  promise: Promise<unknown>
  resolve(value: unknown): void
  reject(error: CoreError): void
}

export function openTab(options: TabOptions): Tab {
  const { account, host } = options
  const timeout = options.timeout ?? 10_000
  const locks = options.locks ?? navigator.locks
  const tab = crypto.randomUUID()
  const page: Document | undefined = globalThis.document

  // The core waits for this lock to learn that the tab is gone.
  let release!: () => void
  const held = new Promise<void>(granted => {
    void locks.request(tabLock(account, tab), () => {
      granted()
      return new Promise<void>(resolve => { release = resolve })
    })
  })

  let statusOrder = 0n
  const status = cell<CoreStatus>({ state: 'connecting', readOnly: false, generation: 0 })
  function show(state: CoreStatus['state'], readOnly = false, generation = 0) {
    status.accept(++statusOrder, Object.freeze({ state, readOnly, generation }))
  }
  const state = () => status.source.getSnapshot().state

  /** Counts connections. A message for an earlier one is dropped. */
  let epoch = 0
  let link: Link | undefined
  /** Whether the core on this link has said where it stands. */
  let greeted = false
  let generation = 0
  let failures = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  let watching: AbortController | undefined
  let pings = 0

  let ids = 0
  const subscriptions = new Map<number, { query: unknown; accept(order: bigint, value: unknown): void }>()
  const pending = new Map<string, Pending>()
  let settled: string[] = []

  const post = (message: TabMessage) => link?.port.postMessage(message)
  const visible = () => page ? page.visibilityState === 'visible' : true
  const online = () => globalThis.navigator?.onLine ?? true
  const asking = () => greeted && (state() === 'active' || status.source.getSnapshot().readOnly)

  function connect(to: { address?: string; steal?: boolean } = {}) {
    const mine = ++epoch
    clearTimeout(timer)
    watching?.abort()
    link?.close()
    greeted = false
    link = host.open(to)
    link.port.onmessage = ({ data }: MessageEvent<CoreMessage>) => {
      if (mine === epoch) receive(data)
    }
    void held.then(() => {
      if (mine !== epoch) return
      post({ type: 'hello', protocol: PROTOCOL, account, tab, visible: visible(), online: online() })
    })
    timer = setTimeout(escalate, timeout)
  }

  /** The core did not answer. Connect once more, then replace it. */
  function escalate() {
    show('connecting')
    connect(++failures === 1 ? {} : { steal: true })
  }

  /** Connect again when the core that answered ends. */
  function watch(instance: string) {
    watching?.abort()
    const mine = epoch
    const control = watching = new AbortController()
    locks.request(instanceLock(account, instance), { signal: control.signal }, () => {}).then(() => {
      if (mine !== epoch) return
      show('connecting')
      connect()
    }, () => {})
  }

  function stop(reason: 'outdated' | 'failed' | 'closed', message: string) {
    ++epoch
    clearTimeout(timer)
    watching?.abort()
    greeted = false
    show(reason)
    // A command sent to an earlier core that ended may have been applied.
    for (const { reject } of pending.values()) reject(new CoreError(reason, message, undefined))
    pending.clear()
  }

  function sendCommand(opId: string, command: unknown) {
    post({ type: 'command', opId, command, settled })
    settled = []
  }

  function subscribeAll() {
    for (const [id, { query }] of subscriptions) post({ type: 'subscribe', id, query })
  }

  function receive(message: CoreMessage) {
    switch (message.type) {
      case 'welcome':
        clearTimeout(timer)
        failures = 0
        greeted = true
        generation = message.generation
        watch(message.instance)
        show('active', false, generation)
        subscribeAll()
        for (const [opId, { command }] of pending) sendCommand(opId, command)
        return
      case 'standby':
        clearTimeout(timer)
        if (message.silent) return connect({ steal: true })
        // In a SharedWorker the holder serves this tab too.
        if (message.address && link?.address && message.address !== link.address) {
          return connect({ address: message.address })
        }
        failures = 0
        greeted = true
        generation = 0
        watch(message.instance)
        show('elsewhere', message.readable)
        if (message.readable) subscribeAll()
        return
      case 'retired':
        if (message.reason === 'superseded') return connect()
        return stop(message.reason, message.reason === 'outdated'
          ? 'a newer build holds the account; reload this tab'
          : 'the core could not open its storage')
      case 'snapshot':
        if (message.generation !== generation) return
        // Each connection starts a new order, so a new core's first value replaces the last one's.
        subscriptions.get(message.id)?.accept((BigInt(epoch) << 64n) | BigInt(message.sequence), message.value)
        return
      case 'result': {
        const waiting = pending.get(message.opId)
        if (!waiting) return
        pending.delete(message.opId)
        settled.push(message.opId)
        if (message.ok) waiting.resolve(message.value)
        else waiting.reject(new CoreError('rejected', message.error, false))
        return
      }
      case 'pong':
        if (message.id === pings) clearTimeout(timer)
    }
  }

  /** A core can hold its lock and answer nothing. Ask when the page is shown again. */
  function check() {
    if (!greeted) return
    clearTimeout(timer)
    post({ type: 'ping', id: ++pings })
    timer = setTimeout(escalate, timeout)
  }

  function visibilityChanged() {
    if (greeted) post({ type: 'visible', visible: visible() })
    if (visible()) check()
  }
  function onlineChanged() {
    if (greeted) post({ type: 'online', online: online() })
  }
  page?.addEventListener('visibilitychange', visibilityChanged)
  // A page restored from the back/forward cache is shown without a visibility change.
  globalThis.addEventListener?.('pageshow', visibilityChanged)
  globalThis.addEventListener?.('online', onlineChanged)
  globalThis.addEventListener?.('offline', onlineChanged)

  connect()

  return {
    status: status.source,
    source<T>(query: unknown, initial: T) {
      const id = ++ids
      const { source, accept } = cell(initial)
      const subscription = { query, accept: accept as (order: bigint, value: unknown) => void }
      let listeners = 0
      return {
        getSnapshot: source.getSnapshot,
        subscribe(changed) {
          const release = source.subscribe(changed)
          if (++listeners === 1 && !subscriptions.has(id)) {
            subscriptions.set(id, subscription)
            if (asking()) post({ type: 'subscribe', id, query })
          }
          let released = false
          return () => {
            if (released) return
            released = true
            release()
            if (--listeners) return
            // A view that subscribes again at once keeps the core's subscription.
            queueMicrotask(() => {
              if (listeners || !subscriptions.delete(id)) return
              if (asking()) post({ type: 'unsubscribe', id })
            })
          }
        }
      }
    },
    send<R>(command: unknown, opId: string = crypto.randomUUID()) {
      const sent = pending.get(opId)
      if (sent) return sent.promise as Promise<R>
      const now = state()
      if (now === 'outdated' || now === 'failed' || now === 'closed') {
        return Promise.reject(new CoreError(now, `the core is ${now}`, false))
      }
      if (now === 'elsewhere') {
        return Promise.reject(new CoreError('elsewhere', 'another tab holds the account', false))
      }
      let resolve!: (value: unknown) => void
      let reject!: (error: CoreError) => void
      const promise = new Promise<unknown>((yes, no) => { resolve = yes; reject = no })
      pending.set(opId, { command, promise, resolve, reject })
      if (now === 'active' && greeted) sendCommand(opId, command)
      return promise as Promise<R>
    },
    close() {
      if (state() === 'closed') return
      stop('closed', 'the tab closed its connection')
      page?.removeEventListener('visibilitychange', visibilityChanged)
      globalThis.removeEventListener?.('pageshow', visibilityChanged)
      globalThis.removeEventListener?.('online', onlineChanged)
      globalThis.removeEventListener?.('offline', onlineChanged)
      link?.close()
      void held.then(() => release())
    }
  }
}
