import {
  PROTOCOL, channelName, coreLock, instanceLock, parseWorkerName, tabLock,
  type CoreMessage, type PeerMessage, type Retired, type TabMessage
} from './whit-core-protocol.js'

/** One row, or with no key every row of the table. */
export interface Need { table: string; key?: string }

/** The rows a transaction declared. Reading any other row throws. */
export interface Rows {
  get(table: string, key: string): unknown
  /** In key order. Needs the whole table declared. */
  all(table: string): [key: string, value: unknown][]
}

export interface Tx extends Rows {
  put(table: string, key: string, value: unknown): void
  delete(table: string, key: string): void
}

/**
 * Where a core keeps its rows. Callbacks are synchronous, so the rows they
 * touch are declared before the transaction starts. An implementation runs
 * one transaction at a time.
 */
export interface Storage {
  /**
   * Advance the generation and return it. The core calls this once, holding
   * the account lock. Reject with an error named `OutdatedBuild` when a
   * higher build has written the data.
   */
  open(build: number): Promise<number>
  read<T>(needs: Need[], view: (rows: Rows) => T): Promise<T>
  /**
   * Run `change` and make its writes durable together, or none of them if it
   * throws. In the same transaction, reject with an error named
   * `StaleGeneration` unless `generation` is still the latest.
   */
  write<T>(generation: number, needs: Need[], change: (tx: Tx) => T): Promise<T>
}

/** The app's data and rules. Queries and commands are JSON values. */
export interface Model<Query, Snapshot, Command, Result> {
  reads(query: Query): Need[]
  /** A complete value for the tab, including any loading or failed state. */
  read(rows: Rows, query: Query): Snapshot
  writes(command: Command): Need[]
  /** Throw to refuse the command. Nothing is written then. */
  apply(tx: Tx, command: Command): Result
}

export interface CoreOptions<Query, Snapshot, Command, Result> {
  /** One core writes for an account at a time. */
  account: string
  /** The app's release, as an integer that rises. A core retires when a higher one arrives. */
  build: number
  storage: Storage
  model: Model<Query, Snapshot, Command, Result>
  /** How tabs of another core of this build can connect here, if they can. */
  address?: string
  /** Take the account from a holder that stopped answering. */
  steal?: boolean
  /** Whether a core that waits for the account serves reads from the storage. */
  standby?: 'closed' | 'read'
  /** How long to wait for the holder to answer before calling it silent, in ms. */
  holderTimeout?: number
  locks?: LockManager
  /** Foreground while any tab is visible. Online follows the last report of a tab. */
  onEnvironment?(environment: { foreground: boolean; online: boolean }): void
  /** The core has released its locks and answers only that it retired. */
  onStop?(reason: Retired): void
}

export interface Core {
  /** Serve one tab. The core learns nothing else about where it runs. */
  connect(port: MessagePort): void
}

/** Records of applied commands, kept until the tab has their replies. */
const OPS = 'whit.ops'

interface Connection {
  port: MessagePort
  tab?: string
  visible: boolean
  subscriptions: Map<number, Subscription>
}

interface Entry {
  key: string
  query: unknown
  needs: Need[]
  /** 0 until the first read. Then the sequence of the last change. */
  version: number
  text?: string
  value?: unknown
  subscribers: Set<Subscription>
}

interface Subscription {
  connection: Connection
  id: number
  entry: Entry
  sent: number
}

export function startCore<Query, Snapshot, Command, Result>(
  options: CoreOptions<Query, Snapshot, Command, Result>
): Core {
  const { account, build, storage, model, address } = options
  const locks = options.locks ?? navigator.locks
  const readable = options.standby === 'read'
  const instance = crypto.randomUUID()
  const channel = new BroadcastChannel(channelName(account))
  const connections = new Set<Connection>()
  const watched = new Set<string>()
  const queries = new Map<string, Entry>()

  let state: 'waiting' | 'active' | 'stopped' = 'waiting'
  let retired: Retired | undefined
  /** This core holds the account lock, even if it has not opened the storage yet. */
  let holding = false
  let holder: { address?: string } | 'silent' | undefined
  let generation = 0
  let sequence = 0
  let online = true
  let environment = { foreground: false, online }
  /** Every use of the storage, in order. */
  let work: Promise<unknown> = Promise.resolve()
  let end!: () => void
  const life = new Promise<void>(resolve => { end = resolve })

  function queue<T>(task: () => Promise<T>) {
    const next = work.then(task)
    work = next.catch(() => {})
    return next
  }

  const post = (to: Connection, message: CoreMessage) => to.port.postMessage(message)
  const tell = (message: PeerMessage) => channel.postMessage(message)

  void locks.request(instanceLock(account, instance), () => life)

  const waiting = new AbortController()
  locks.request(coreLock(account), options.steal ? { steal: true } : { signal: waiting.signal }, async () => {
    if (state !== 'waiting') return
    holding = true
    tell({ type: 'held', instance, build, address })
    // Nothing reads or writes before this.
    const opened = await queue(() => storage.open(build))
    if (state !== 'waiting') return
    generation = opened
    state = 'active'
    for (const connection of connections) greet(connection)
    forget()
    await life
  }).catch((error: unknown) => {
    const name = (error as { name?: string } | null)?.name
    // AbortError: another core stole the lock.
    void retire(name === 'OutdatedBuild' ? 'outdated' : name === 'AbortError' ? 'superseded' : 'failed')
    if (name !== 'OutdatedBuild' && name !== 'AbortError') console.error(error)
  })

  const silence = setTimeout(() => {
    if (state !== 'waiting' || holding || holder) return
    holder = 'silent'
    for (const connection of connections) greet(connection)
  }, options.holderTimeout ?? 2000)
  if (!options.steal) tell({ type: 'arrive', instance, build })

  channel.onmessage = ({ data }: MessageEvent<PeerMessage>) => {
    if (state === 'stopped') return
    if (data.type === 'arrive') {
      if (!holding) return
      if (data.build > build) void retire('outdated')
      else tell({ type: 'held', instance, build, address })
    } else if (data.type === 'held') {
      if (data.build > build) return void retire('outdated')
      if (holding) return void retire('superseded')
      holder = { address: data.address }
      for (const connection of connections) greet(connection)
    } else if (!holding && readable) {
      for (const entry of queries.values()) {
        if (entry.needs.some(need => data.tables.includes(need.table))) void queue(() => refresh(entry))
      }
    }
  }

  /** Say where this core stands. The tab subscribes again after it. */
  function greet(connection: Connection) {
    if (connection.tab === undefined) return
    for (const id of [...connection.subscriptions.keys()]) unsubscribe(connection, id)
    if (state === 'stopped') post(connection, { type: 'retired', reason: retired! })
    else if (state === 'active') post(connection, { type: 'welcome', instance, generation })
    else if (holder === 'silent') post(connection, { type: 'standby', instance, silent: true, readable: false })
    else if (holder) post(connection, { type: 'standby', instance, address: holder.address, silent: false, readable })
  }

  function drop(connection: Connection) {
    if (!connections.delete(connection)) return
    for (const id of [...connection.subscriptions.keys()]) unsubscribe(connection, id)
    connection.port.close()
    environmentChanged()
  }

  function environmentChanged() {
    const foreground = [...connections].some(c => c.tab !== undefined && c.visible)
    if (foreground === environment.foreground && online === environment.online) return
    environment = { foreground, online }
    options.onEnvironment?.(environment)
  }

  /** A port never says that its tab closed. The tab's lock does. */
  function watch(tab: string) {
    if (watched.has(tab)) return
    watched.add(tab)
    void locks.request(tabLock(account, tab), () => {
      watched.delete(tab)
      for (const connection of [...connections]) if (connection.tab === tab) drop(connection)
      forget()
    })
  }

  /** Drop the command records of tabs that have closed. Nothing can ask for them again. */
  function forget() {
    void queue(async () => {
      if (state !== 'active') return
      const records = await storage.read([{ table: OPS }], rows => rows.all(OPS)) as [string, { tab: string }][]
      const closed = new Set<string>()
      for (const tab of new Set(records.map(([, record]) => record.tab))) {
        const free = await locks.request(tabLock(account, tab), { ifAvailable: true }, async lock => lock !== null)
        if (free) closed.add(tab)
      }
      const keys = records.filter(([, record]) => closed.has(record.tab)).map(([key]) => key)
      if (!keys.length) return
      await storage.write(generation, keys.map(key => ({ table: OPS, key })), tx => {
        for (const key of keys) tx.delete(OPS, key)
      })
    }).catch(stale)
  }

  function stale(error: unknown) {
    if ((error as { name?: string } | null)?.name === 'StaleGeneration') void retire('superseded')
    else console.error(error)
  }

  function subscribe(connection: Connection, id: number, query: unknown) {
    if (state !== 'active' && !(state === 'waiting' && readable)) return
    unsubscribe(connection, id)
    const key = JSON.stringify(query)
    let entry = queries.get(key)
    if (!entry) {
      const created: Entry = {
        key, query, needs: model.reads(query as Query), version: 0, subscribers: new Set()
      }
      queries.set(key, entry = created)
      void queue(() => refresh(created)).catch(stale)
    }
    const subscription = { connection, id, entry, sent: 0 }
    entry.subscribers.add(subscription)
    connection.subscriptions.set(id, subscription)
    deliver(subscription)
  }

  function unsubscribe(connection: Connection, id: number) {
    const subscription = connection.subscriptions.get(id)
    if (!subscription) return
    connection.subscriptions.delete(id)
    const { entry } = subscription
    entry.subscribers.delete(subscription)
    if (!entry.subscribers.size) queries.delete(entry.key)
  }

  /** Read a query once for every tab, and publish only a value that changed. */
  async function refresh(entry: Entry) {
    if (state === 'stopped' || !entry.subscribers.size) return
    const value = await storage.read(entry.needs, rows => model.read(rows, entry.query as Query))
    const text = JSON.stringify(value)
    if (entry.version && text === entry.text) return
    entry.text = text
    entry.value = value
    entry.version = ++sequence
    for (const subscription of entry.subscribers) deliver(subscription)
  }

  /** A hidden tab gets its first value, then waits until it is visible again. */
  function deliver(subscription: Subscription) {
    const { connection, entry } = subscription
    if (subscription.sent >= entry.version || (subscription.sent && !connection.visible)) return
    subscription.sent = entry.version
    post(connection, {
      type: 'snapshot', id: subscription.id, generation, sequence: entry.version, value: entry.value
    })
  }

  async function run(connection: Connection, message: Extract<TabMessage, { type: 'command' }>) {
    if (state !== 'active') return
    const { opId, settled } = message
    const command = message.command as Command
    const written = new Set<string>()
    let reply: CoreMessage
    try {
      const needs = [OPS_ROW(opId), ...settled.map(OPS_ROW), ...model.writes(command)]
      const value = await storage.write(generation, needs, tx => {
        for (const done of settled) if (done !== opId) tx.delete(OPS, done)
        // The record and the change commit together, so a command sent again finds its result.
        const record = tx.get(OPS, opId) as { value: Result } | undefined
        if (record) return record.value
        const value = model.apply({
          get: (table, key) => tx.get(table, key),
          all: table => tx.all(table),
          put(table, key, value) { written.add(table); tx.put(table, key, value) },
          delete(table, key) { written.add(table); tx.delete(table, key) }
        }, command)
        tx.put(OPS, opId, { tab: connection.tab, value })
        return value
      })
      reply = { type: 'result', opId, ok: true, value }
    } catch (error) {
      // A core of an older generation says nothing. The tab asks the next one.
      if ((error as { name?: string } | null)?.name === 'StaleGeneration') return void retire('superseded')
      written.clear()
      reply = { type: 'result', opId, ok: false, error: error instanceof Error ? error.message : String(error) }
    }
    if (written.size) {
      for (const entry of [...queries.values()]) {
        if (entry.needs.some(need => written.has(need.table))) await refresh(entry).catch(stale)
      }
      tell({ type: 'changed', instance, tables: [...written] })
    }
    post(connection, reply)
  }

  function receive(connection: Connection, message: TabMessage) {
    if (message.type === 'hello') {
      if (message.protocol !== PROTOCOL || message.account !== account) {
        return post(connection, { type: 'retired', reason: 'outdated' })
      }
      // The tab connected again. Its earlier port is dead.
      for (const other of [...connections]) if (other !== connection && other.tab === message.tab) drop(other)
      connection.tab = message.tab
      connection.visible = message.visible
      online = message.online
      watch(message.tab)
      greet(connection)
      return environmentChanged()
    }
    if (connection.tab === undefined || state === 'stopped') return
    switch (message.type) {
      case 'subscribe': return subscribe(connection, message.id, message.query)
      case 'unsubscribe': return unsubscribe(connection, message.id)
      case 'command':
        if (state === 'active') void queue(() => run(connection, message))
        else post(connection, { type: 'result', opId: message.opId, ok: false, error: 'another core holds the account' })
        return
      case 'visible':
        connection.visible = message.visible
        if (message.visible) for (const subscription of connection.subscriptions.values()) deliver(subscription)
        return environmentChanged()
      case 'online':
        online = message.online
        return environmentChanged()
      case 'ping': return post(connection, { type: 'pong', id: message.id })
    }
  }

  async function retire(reason: Retired) {
    if (state === 'stopped') return
    state = 'stopped'
    retired = reason
    clearTimeout(silence)
    // Finish the write in progress. Later commands get no reply.
    await work
    for (const connection of connections) greet(connection)
    waiting.abort()
    end()
    channel.close()
    options.onStop?.(reason)
  }

  return {
    connect(port) {
      const connection: Connection = { port, visible: false, subscriptions: new Map() }
      connections.add(connection)
      port.onmessage = ({ data }: MessageEvent<TabMessage>) => {
        try {
          receive(connection, data)
        } catch (error) {
          console.error(error)
        }
      }
    }
  }
}

const OPS_ROW = (key: string): Need => ({ table: OPS, key })

/** Where a worker places a core. */
export interface Place {
  account: string
  address?: string
  steal: boolean
  onStop(reason: Retired): void
}

/**
 * Run a core in this SharedWorker or dedicated Worker, named by `workerName`.
 * A core that lost the account starts again and waits, so its tabs find the
 * new holder. Call once, when the worker's script starts.
 */
export function serve(start: (place: Place) => Core) {
  const scope = globalThis as unknown as {
    name: string
    onconnect?: ((event: MessageEvent) => void) | null
    onmessage: ((event: MessageEvent) => void) | null
  }
  const shared = 'onconnect' in scope
  const { account, steal } = parseWorkerName(scope.name)
  const place = (steal: boolean): Place => ({
    account,
    address: shared ? scope.name : undefined,
    steal,
    onStop(reason) {
      if (reason === 'superseded') core = start(place(false))
    }
  })
  let core = start(place(steal))
  const connect = (event: MessageEvent) => {
    const [port] = event.ports
    if (port) core.connect(port)
  }
  if (shared) scope.onconnect = connect
  else scope.onmessage = connect
}
