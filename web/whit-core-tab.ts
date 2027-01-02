import {
  PROTOCOL, duration, instanceLock, jsonSize, limitsWith, opIdOf, parseOpId, readCoreMessage, tabLock, workerName,
  type CoreMessage, type Limits, type TabMessage
} from './whit-core-protocol.js'
import { advance, appliedOf, fresh, named, type Op, type Unresolved } from './whit-core-op.js'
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

/**
 * Why a command did not resolve. `applied` is false when nothing was applied
 * and nothing will be. It is undefined when a core may have applied the
 * command and the tab cannot tell. Then send it again with `opId`, from this
 * tab or another: the core answers with what became of it, or applies it now.
 */
export class CoreError extends Error {
  /**
   * `timeout`: the command's deadline passed. `cancelled`: its signal aborted.
   * The others name the state of the core, and `rejected` a refusal by it.
   */
  reason: 'rejected' | 'elsewhere' | 'outdated' | 'failed' | 'closed' | 'timeout' | 'cancelled'
  applied: false | undefined
  /**
   * The name of the command, if it was ever posted to a core. Pass it to
   * `send` with the same command to ask again. A command that never left
   * the tab has none and needs none: it was not applied.
   */
  opId: string | undefined
  /** `op` is what the tab knows of the command. Only a refused one was certainly not applied. */
  constructor(reason: CoreError['reason'], message: string, op: Unresolved, opId?: string) {
    super(message)
    this.name = 'CoreError'
    this.reason = reason
    this.applied = appliedOf(op)
    this.opId = opId
  }
}

export interface TabOptions {
  account: string
  host: CoreHost
  /** How long a core may take to answer a connection or a check, in ms. */
  timeout?: number
  /**
   * How long a command may wait for its result, in whole ms, whatever the
   * reason: no core, a slow one, or lost replies. Then its promise is
   * rejected with `timeout`, and with `applied` undefined if a core may have
   * it. The default is 30 times `timeout`.
   */
  deadline?: number
  limits?: Partial<Limits>
  locks?: LockManager
}

export interface Tab {
  status: Source<CoreStatus>
  /**
   * The core's value for a query, and `initial` until the first arrives. The
   * core is asked only while the source has a listener. Keep the source for
   * as long as the view shows the query. The query is a JSON value within
   * the size limit, or this throws. So does a subscription beyond the limit.
   */
  source<T>(query: unknown, initial: T): Source<T>
  /**
   * Resolve once the change is durable. The tab posts the command again if
   * the core is replaced or does not answer, and it is applied once. Commands
   * reach the core in the order of these calls. The command is a JSON value.
   *
   * Leave `opId` out for a new command. Pass the `opId` of a rejection whose
   * `applied` is undefined, with the same command, to find out what became
   * of that one. Any other text throws.
   */
  send<R>(command: unknown, opId?: string, options?: SendOptions): Promise<R>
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

export interface SendOptions {
  /** Abort to stop waiting. The promise is rejected with `cancelled`. A core may still apply the command. */
  signal?: AbortSignal
  /** A shorter time than the tab's `deadline`, in ms. */
  deadline?: number
}

/** How often a command is posted again before the tab only asks what became of it. */
const RESENDS = 4

interface Pending {
  command: unknown
  /** Unsent, or unknown once a core may have it. */
  op: Op
  /** The sender and number it is posted under. A new command gets them when it is first posted. */
  name?: { sender: number; seq: number }
  /** When to ask the core again, and how often that was done. */
  next: number
  asked: number
  /** When `send` was called, and how long the command may wait. */
  started: number
  wait: number
  release?(): void
  promise: Promise<unknown>
  resolve(value: unknown): void
  reject(error: CoreError): void
}

export function openTab(options: TabOptions): Tab {
  const { account, host } = options
  const timeout = duration('timeout', options.timeout ?? 10_000)
  const deadline = duration('deadline', options.deadline ?? Math.min(timeout * 30, 0x7fffffff))
  const steady = () => performance.now()
  const limits = limitsWith(options.limits)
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
  /** A ping waits for its pong. */
  let checking = false

  let ids = 0
  const subscriptions = new Map<number, { query: unknown; accept(order: bigint, value: unknown): void }>()
  /** Commands without an outcome, in the order of the calls. */
  const pending = new Set<Pending>()
  /** Those that were posted, by opId. */
  const posted = new Map<string, Pending>()
  /** This tab's number as a sender, from the core, and the number of its last command. */
  let sender: number | undefined
  let seq = 0
  /**
   * Own commands that ended without an outcome. The core keeps their
   * outcomes while they are here, so that the caller can ask again by opId.
   */
  const unknown = new Set<number>()
  /** How far the core was told that this sender needs no more answers. */
  let told = 0
  let patience: ReturnType<typeof setTimeout> | undefined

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
    checking = false
    link = host.open(to)
    link.port.onmessage = ({ data }: MessageEvent) => {
      const message = readCoreMessage(data, limits)
      if (message && mine === epoch) receive(message)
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
    clearTimeout(patience)
    patience = undefined
    show(reason)
    for (const waiting of [...pending]) abandon(waiting, reason, message)
  }

  const opId = (waiting: Pending) => waiting.name && opIdOf(waiting.name.sender, waiting.name.seq)
  const own = (waiting: Pending) => waiting.name !== undefined && waiting.name.sender === sender

  /** End a command's promise without a result. What the tab knows of it decides `applied`. */
  function abandon(waiting: Pending, reason: CoreError['reason'], message: string) {
    pending.delete(waiting)
    const name = opId(waiting)
    if (name) posted.delete(name)
    waiting.release?.()
    const op = waiting.op = advance(waiting.op, { type: 'abandoned' })
    // The caller may ask again by opId. Until then the core must keep the outcome.
    if (op.state === 'unknown' && own(waiting)) {
      unknown.add(waiting.name!.seq)
      if (unknown.size > limits.pending) unknown.delete(unknown.values().next().value!)
    }
    waiting.reject(new CoreError(reason, message, op as Unresolved, name))
  }

  /** How much longer a command may wait, in ms. */
  const left = (waiting: Pending) => waiting.wait - (steady() - waiting.started)

  /** Up to which of its own commands this tab needs no answer any more: those before the first it still waits for. */
  function settledUpTo() {
    let first = seq + 1
    for (const waiting of pending) if (own(waiting)) first = Math.min(first, waiting.name!.seq)
    for (const number of unknown) first = Math.min(first, number)
    return first - 1
  }

  function sendCommand(waiting: Pending) {
    if (left(waiting) <= 0) return abandon(waiting, 'timeout', 'the command got no result before its deadline')
    waiting.next = steady() + timeout * 2 ** Math.min(waiting.asked, RESENDS + 2)
    if (!waiting.name) {
      // A new command needs this tab's number. Ask for one, and post when it comes.
      if (sender === undefined) {
        post({ type: 'register' })
        return wake()
      }
      waiting.name = { sender, seq: ++seq }
      posted.set(opId(waiting)!, waiting)
    }
    try {
      post({
        type: 'command', ...waiting.name, command: waiting.command,
        ...(own(waiting) ? { settled: told = Math.max(told, settledUpTo()) } : {})
      })
    } catch (error) {
      // The message could not be copied, so no core has this attempt.
      return abandon(waiting, 'rejected', (error as Error).message)
    }
    waiting.op = advance(waiting.op, { type: 'sent' })
    wake()
  }

  /** Run `askAgain` when the first command is due for it, or for its deadline. */
  function wake() {
    clearTimeout(patience)
    patience = undefined
    const now = steady()
    // Without a core nothing can be sent again. Only the deadlines count then.
    const connected = greeted && state() === 'active'
    let first = Number.POSITIVE_INFINITY
    for (const waiting of pending) {
      first = Math.min(first, left(waiting), connected ? waiting.next - now : Number.POSITIVE_INFINITY)
    }
    if (first < Number.POSITIVE_INFINITY) patience = setTimeout(askAgain, Math.min(Math.max(0, first), 0x7fffffff))
  }

  /**
   * A reply can be lost on its way, and a core can stop answering. Post a
   * command again when no reply came, each time after twice as long. The
   * core answers a copy from what it recorded. After a few copies only ask
   * what became of the command, which applies nothing. At its deadline, give
   * up: nobody may wait for ever, and the caller can ask again by opId.
   */
  function askAgain() {
    const now = steady()
    const connected = greeted && state() === 'active'
    for (const waiting of [...pending]) {
      if (left(waiting) <= 0) {
        abandon(waiting, 'timeout', 'the command got no result before its deadline')
      } else if (connected && waiting.next <= now) {
        if (!waiting.name || ++waiting.asked <= RESENDS) sendCommand(waiting)
        else {
          post({ type: 'inquire', ...waiting.name })
          waiting.next = now + timeout * 2 ** Math.min(waiting.asked, RESENDS + 2)
        }
        check()
      }
    }
    wake()
  }

  /** Tell the core how far this sender needs no more answers. It lets those outcomes go. */
  function acknowledge() {
    if (!greeted || state() !== 'active' || sender === undefined) return
    const upTo = settledUpTo()
    if (upTo <= told) return
    told = upTo
    post({ type: 'settled', sender, seq: upTo })
  }

  /** The core has no record of a sender any more. None of its commands will be applied or answered. */
  function lost(gone: number, message: string) {
    if (gone === sender) {
      sender = undefined
      seq = told = 0
      unknown.clear()
    }
    for (const waiting of [...pending]) {
      if (waiting.name?.sender !== gone) continue
      if (waiting.op.state === 'unknown' && waiting.op.sends === 1) {
        // Its one copy went to a core that no longer knows the sender, so it was
        // not applied and never will be under that name. It can go out as new.
        posted.delete(opId(waiting)!)
        waiting.name = undefined
        waiting.op = fresh
        waiting.asked = 0
      } else abandon(waiting, 'rejected', message)
    }
    // Commands without a name go out under a new number.
    for (const waiting of [...pending]) if (!waiting.name) sendCommand(waiting)
  }

  /** What the core may have missed while it was not listening. */
  function introduce() {
    post({ type: 'visible', visible: visible() })
    post({ type: 'online', online: online() })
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
        introduce()
        // Before any listener hears of it and sends another, so that they keep their order.
        for (const waiting of [...pending]) sendCommand(waiting)
        show('active', false, generation)
        acknowledge()
        return
      case 'sender':
        // An answer to an earlier request can still arrive. The first number is the tab's.
        if (sender !== undefined) return
        sender = message.sender
        for (const waiting of [...pending]) if (!waiting.name) sendCommand(waiting)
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
        introduce()
        // This tab cannot write until the other closes. Nothing waits for that unseen.
        for (const waiting of [...pending]) {
          abandon(waiting, 'elsewhere', waiting.op.state === 'unsent'
            ? 'another tab holds the account'
            : 'the core that had this command is gone')
        }
        show('elsewhere', message.readable)
        return
      case 'retired':
        if (message.reason === 'superseded') return connect()
        if (message.reason === 'outdated') return stop('outdated', 'a newer build holds the account; reload this tab')
        return stop('failed', 'the core could not open its storage')
      case 'snapshot':
        if (message.generation !== generation) return
        // Each connection starts a new order, so a new core's first value replaces the last one's.
        subscriptions.get(message.id)?.accept((BigInt(epoch) << 64n) | BigInt(message.sequence), message.value)
        return
      case 'result': {
        const name = opIdOf(message.sender, message.seq)
        const waiting = posted.get(name)
        if (!waiting) return
        if (message.ok) {
          waiting.op = advance(waiting.op, { type: 'result', value: message.value })
        } else if (message.gone) {
          return lost(message.sender, message.error)
        } else if (message.applied === false) {
          waiting.op = advance(waiting.op, { type: 'absent' })
        } else if (message.applied === 'untouched') {
          waiting.op = advance(waiting.op, { type: 'untouched' })
        } else {
          // The core cannot say. Keep waiting, and ask again when the command is due.
          return
        }
        pending.delete(waiting)
        posted.delete(name)
        waiting.release?.()
        if (waiting.op.state === 'applied') waiting.resolve(waiting.op.value)
        else {
          if (waiting.op.state === 'unknown' && own(waiting)) unknown.add(message.seq)
          waiting.reject(new CoreError('rejected', (message as { error: string }).error, waiting.op as Unresolved, name))
        }
        // An outcome the caller has needs no more answers from the core.
        if (waiting.op.state !== 'unknown' && message.sender === sender) unknown.delete(message.seq)
        queueMicrotask(acknowledge)
        wake()
        return
      }
      case 'pong':
        if (message.id !== pings) return
        checking = false
        clearTimeout(timer)
    }
  }

  /** A core can hold its lock and answer nothing. Ask when the page is shown again. */
  function check() {
    // A check that still waits keeps its deadline. A new one must not move it.
    if (!greeted || checking) return
    checking = true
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
    source<T>(asked: unknown, initial: T) {
      if (jsonSize(asked, limits.json) === undefined) {
        throw new RangeError('a query must be a JSON value within the size limit')
      }
      const query: unknown = JSON.parse(JSON.stringify(asked))
      const id = ++ids
      const { source, accept } = cell(initial)
      const subscription = { query, accept: accept as (order: bigint, value: unknown) => void }
      let listeners = 0
      return {
        getSnapshot: source.getSnapshot,
        subscribe(changed) {
          const release = source.subscribe(changed)
          if (!listeners && !subscriptions.has(id) && subscriptions.size >= limits.subscriptions) {
            release()
            throw new RangeError(`a tab may have ${limits.subscriptions} subscriptions`)
          }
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
    send<R>(asked: unknown, again?: string, more: SendOptions = {}) {
      const name = again === undefined ? undefined : parseOpId(again)
      if (again !== undefined && !name) throw new TypeError('an opId comes from the rejection of an earlier send')
      const sent = again === undefined ? undefined : posted.get(again)
      if (sent) return sent.promise as Promise<R>
      // A new command was sent by nobody. One that is sent again by its opId may have been.
      const op = advance(name ? named : fresh, { type: 'abandoned' }) as Unresolved
      const refuse = (reason: CoreError['reason'], message: string) =>
        Promise.reject(new CoreError(reason, message, op, again))
      if (jsonSize(asked, limits.json) === undefined) {
        return refuse('rejected', 'a command must be a JSON value within the size limit')
      }
      if (pending.size >= limits.pending) return refuse('rejected', `${limits.pending} commands are waiting for a reply`)
      if (more.deadline !== undefined && !(duration('deadline', more.deadline) <= deadline)) {
        throw new RangeError(`a command's deadline may be shorter than the tab's (${deadline} ms), not longer`)
      }
      if (more.signal?.aborted) return refuse('cancelled', 'the command was cancelled')
      const now = state()
      if (now === 'outdated' || now === 'failed' || now === 'closed') return refuse(now, `the core is ${now}`)
      if (now === 'elsewhere') return refuse('elsewhere', 'another tab holds the account')
      // A copy that later changes by the caller do not reach.
      const command: unknown = JSON.parse(JSON.stringify(asked))
      let resolve!: (value: unknown) => void
      let reject!: (error: CoreError) => void
      const promise = new Promise<unknown>((yes, no) => { resolve = yes; reject = no })
      const waiting: Pending = {
        command, op: name ? named : fresh, name, promise, resolve, reject,
        next: Number.POSITIVE_INFINITY, asked: 0, started: steady(), wait: more.deadline ?? deadline
      }
      pending.add(waiting)
      if (again !== undefined) posted.set(again, waiting)
      if (more.signal) {
        const cancel = () => {
          if (pending.has(waiting)) abandon(waiting, 'cancelled', 'the command was cancelled')
          wake()
        }
        more.signal.addEventListener('abort', cancel, { once: true })
        waiting.release = () => more.signal!.removeEventListener('abort', cancel)
      }
      if (now === 'active' && greeted) sendCommand(waiting)
      else wake()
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
