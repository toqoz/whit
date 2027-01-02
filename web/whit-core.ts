import {
  ERROR_LENGTH, PROTOCOL, RESERVED, RETENTION, channelName, coreLock, duration, instanceLock, jsonSize, limitsWith,
  parseWorkerName, windows,
  readPeerMessage, readTabMessage, refusedCommand, tabLock,
  type CoreMessage, type Limits, type PeerMessage, type Retired, type TabMessage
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
  /** The generation stored now. The core reads it once it holds the account lock. */
  generation(): Promise<number>
  /**
   * In one transaction, advance the generation from `observed` and return
   * the new one. Reject with an error named `StaleGeneration` if the stored
   * generation is no longer `observed`, `AbortError` if `signal` has aborted
   * by then, and `OutdatedBuild` if a higher build has written the data.
   * A core that lost its lock while it waited here must not advance.
   */
  open(build: number, observed: number, signal: AbortSignal): Promise<number>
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
  /** Throw to refuse the command. Nothing is written then. The result is a JSON value. */
  apply(tx: Tx, command: Command): Result
  /**
   * Whether a JSON value from a tab is one of the app's queries or commands.
   * Without these the model gets any JSON value. Whit Build is to generate
   * them. One that throws counts as a no.
   */
  isQuery?(value: unknown): boolean
  isCommand?(value: unknown): boolean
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
  /**
   * How long the core remembers what became of a command, in ms. Within this
   * time the same `opId` is not applied again, whichever tab sends it, and a
   * command the core refused stays refused. The default is 30 days.
   */
  retention?: number
  /**
   * The longest deadline a tab of this core may have for a command, in ms.
   * At most half of `retention`, so that a copy of a command always finds
   * the record of the first. The default is 5 minutes.
   */
  deadline?: number
  /** The time in ms, for `retention`. The default is Date.now. */
  now?(): number
  limits?: Partial<Limits>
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

/**
 * What became of each command, by opId, for `retention` after it was decided.
 * A command is applied or refused once, and this is the only place that says
 * which. A result can go early, when a tab has it. The fact that the command
 * was applied stays.
 */
const OPS = 'whit.ops'

interface Connection {
  port: MessagePort
  tab?: string
  visible: boolean
  subscriptions: Map<number, Subscription>
  /** Commands accepted and not yet answered, by opId. */
  running: Set<string>
}

type Fate = { at: number } & ({ value: unknown } | { spent: true } | { refused: string })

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
  const limits = limitsWith(options.limits)
  const holderTimeout = duration('holderTimeout', options.holderTimeout ?? 2000)
  const { retention, deadline } = windows(options.retention ?? RETENTION, options.deadline ?? 5 * 60 * 1000)
  const clock = options.now ?? Date.now
  const instance = crypto.randomUUID()
  const channel = new BroadcastChannel(channelName(account))
  const connections = new Set<Connection>()
  const watched = new Set<string>()
  const queries = new Map<string, Entry>()

  let state: 'waiting' | 'active' | 'stopped' = 'waiting'
  let retired: Retired | undefined
  /** This core holds the account lock, even if it has not opened the storage yet. */
  let holding = false
  let holder: { instance: string; address?: string } | 'silent' | undefined
  /** The question to the holder that still waits for its answer. */
  let asked: number | undefined
  let questions = 0
  let sweeping: ReturnType<typeof setInterval> | undefined
  let silence: ReturnType<typeof setTimeout> | undefined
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

  function post(to: Connection, message: CoreMessage) {
    try {
      return to.port.postMessage(message)
    } catch (error) {
      // A value that cannot be copied. For a snapshot the tab keeps what it has.
      console.error(error)
    }
    if (message.type !== 'result') return
    try {
      // The tab must not wait for a reply that cannot come. The command may well
      // be applied, so this says nothing about that. The tab can ask with the same opId.
      to.port.postMessage({
        type: 'result', opId: message.opId, ok: false, applied: null,
        error: 'the reply could not be sent'
      } satisfies CoreMessage)
    } catch {
      // Nothing gets through. The tab connects again when its next check goes unanswered.
      drop(to)
    }
  }
  const tell = (message: PeerMessage) => channel.postMessage(message)
  const named = (error: unknown) => (error as { name?: string } | null)?.name

  const instanceName = instanceLock(account, instance)
  void locks.request(instanceName, () => life)

  /** Aborts when another core steals the account lock from this one. */
  const ownership = new AbortController()

  /**
   * Whether the account lock is still this core's. The question goes to the
   * lock manager and back, so a theft before it was asked is known by then.
   */
  async function holds() {
    const { held = [] } = await locks.query()
    if (ownership.signal.aborted || state !== 'waiting') return false
    // Locks name the worker that holds them. This core's own lock tells which one that is.
    const mine = held.find(lock => lock.name === instanceName)?.clientId
    const owner = held.find(lock => lock.name === coreLock(account))?.clientId
    return mine === undefined || owner === mine
  }

  /**
   * Advance the generation, but only as the holder of the lock. A core that
   * was robbed before it observed the generation sees so in `holds`. One
   * robbed after that finds the generation moved, or moves it first and is
   * then passed by the thief, which starts from the moved one.
   */
  async function open() {
    for (;;) {
      const observed = await storage.generation()
      if (!await holds()) return undefined
      try {
        return await storage.open(build, observed, ownership.signal)
      } catch (error) {
        // A core that lost the lock advanced in between. Go after it.
        if (named(error) !== 'StaleGeneration') throw error
      }
    }
  }

  const waiting = new AbortController()
  locks.request(coreLock(account), options.steal ? { steal: true } : { signal: waiting.signal }, async () => {
    if (state !== 'waiting') return
    holding = true
    tell({ type: 'held', instance, build, address })
    // Nothing reads or writes before this.
    const opened = await queue(open)
    if (state !== 'waiting') return
    if (opened === undefined) return void retire('superseded')
    generation = opened
    state = 'active'
    for (const connection of connections) greet(connection)
    forget()
    // A core can run for longer than it keeps a record.
    sweeping = setInterval(forget, Math.min(Math.max(retention / 2, 1000), 60 * 60 * 1000))
    await life
  }).catch((error: unknown) => {
    const name = named(error)
    // AbortError: another core stole the lock.
    if (name === 'AbortError') ownership.abort()
    void retire(name === 'OutdatedBuild' ? 'outdated' : name === 'AbortError' ? 'superseded' : 'failed')
    if (name !== 'OutdatedBuild' && name !== 'AbortError') console.error(error)
  })

  /**
   * Ask who holds the account. No answer in time means the holder is stuck.
   * Only an answer to this question counts, not one to an earlier question
   * and not the holder's announcement, either of which can arrive late.
   */
  function probe() {
    if (state !== 'waiting' || holding) return
    clearTimeout(silence)
    const mine = asked = ++questions
    tell({ type: 'arrive', instance, build, probe: mine })
    silence = setTimeout(() => {
      if (state !== 'waiting' || holding || asked !== mine) return
      holder = 'silent'
      for (const connection of connections) greet(connection)
    }, holderTimeout)
  }
  if (!options.steal) probe()

  channel.onmessage = (event: MessageEvent) => {
    const data = readPeerMessage(event.data)
    if (!data || state === 'stopped') return
    if (data.type === 'arrive') {
      // A newer build exists. This one must not write again, and must not take the account later.
      if (data.build > build) return void retire('outdated')
      if (holding) tell({ type: 'held', instance, build, address, to: data.instance, probe: data.probe })
      // The older core may have started listening after this one arrived.
      else if (data.build < build) tell({ type: 'arrive', instance, build, probe: ++questions })
    } else if (data.type === 'held') {
      if (data.build > build) return void retire('outdated')
      // An older build holds the account. Ask it to hand over.
      if (data.build < build) return tell({ type: 'arrive', instance, build, probe: ++questions })
      // A core that was robbed and does not know it yet still says this.
      // The lock tells a holder when it is robbed, not another core's word.
      if (holding) return
      const answers = data.to === instance && data.probe === asked
      if (answers) asked = undefined
      const known = holder !== undefined && holder !== 'silent' && holder.instance === data.instance
      if (known && !answers) return
      holder = { instance: data.instance, address: data.address }
      if (!known || holder.address !== data.address) for (const connection of connections) greet(connection)
      // A claim that answers nothing may be old. Ask the core that made it.
      if (!answers) probe()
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
    else if (state === 'active') post(connection, { type: 'welcome', instance, generation, retention })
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

  const brief = (error: unknown) => (error instanceof Error ? error.message : String(error)).slice(0, ERROR_LENGTH)

  /** The record of a command, unless it is older than `retention`. Then it counts as never made. */
  function fateOf(record: unknown) {
    const fate = record as Fate | undefined
    return fate && fate.at > clock() - retention ? fate : undefined
  }

  /** What a tab hears of a command that was decided. */
  function answer(opId: string, fate: Fate): CoreMessage {
    if ('value' in fate) return { type: 'result', opId, ok: true, value: fate.value }
    return 'refused' in fate
      ? { type: 'result', opId, ok: false, applied: false, error: fate.refused }
      : { type: 'result', opId, ok: false, applied: true, error: 'the command was applied, and a tab already has its result' }
  }

  /** Drop the records older than `retention`. Until then every command keeps its fate. */
  function forget() {
    void queue(async () => {
      if (state !== 'active') return
      const records = await storage.read([{ table: OPS }], rows => rows.all(OPS))
      const keys = records.filter(([, record]) => !fateOf(record)).map(([key]) => key)
      if (!keys.length) return
      await storage.write(generation, keys.map(OPS_ROW), tx => {
        for (const key of keys) if (!fateOf(tx.get(OPS, key))) tx.delete(OPS, key)
      })
    }).catch(stale)
  }

  /**
   * A tab has these results. Let the results go and keep that the commands
   * were applied: another tab may still wait for a reply to the same opId.
   */
  function settle(opIds: string[]) {
    void queue(async () => {
      if (state !== 'active') return
      await storage.write(generation, opIds.map(OPS_ROW), tx => {
        for (const opId of opIds) {
          const fate = fateOf(tx.get(OPS, opId))
          if (fate && 'value' in fate) tx.put(OPS, opId, { at: fate.at, spent: true } satisfies Fate)
        }
      })
    }).catch(stale)
  }

  /** Tell a tab what became of a command, if that is decided. Nothing is applied here. */
  function inquire(connection: Connection, opId: string) {
    void queue(async () => {
      if (state !== 'active') return
      const fate = fateOf(await storage.read([OPS_ROW(opId)], rows => rows.get(OPS, opId)))
      if (fate) post(connection, answer(opId, fate))
    }).catch(stale)
  }

  /** The rows a model asked for, none of them in the core's own tables. */
  function own(needs: Need[]) {
    for (const { table } of needs) reserved(table)
    return needs
  }
  function reserved(table: string) {
    if (table.startsWith(RESERVED)) throw new Error(`the table ${table} belongs to the core, not to the model`)
  }

  /** Whether the model takes a value. A check that throws does not. */
  function accepts(check: ((value: unknown) => boolean) | undefined, value: unknown) {
    try {
      return check?.call(model, value) !== false
    } catch (error) {
      console.error(error)
      return false
    }
  }

  function stale(error: unknown) {
    if (named(error) === 'StaleGeneration') void retire('superseded')
    else console.error(error)
  }

  function subscribe(connection: Connection, id: number, query: unknown) {
    if (state !== 'active' && !(state === 'waiting' && readable)) return
    unsubscribe(connection, id)
    if (connection.subscriptions.size >= limits.subscriptions || !accepts(model.isQuery, query)) {
      return console.warn('whit: a subscription beyond the limits, or for no query of the model, was ignored')
    }
    const key = JSON.stringify(query)
    let entry = queries.get(key)
    if (!entry) {
      const created: Entry = {
        key, query, needs: own(model.reads(query as Query)), version: 0, subscribers: new Set()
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
    const value = await storage.read(entry.needs, rows => model.read(rows, entry.query as Query)) ?? null
    if (jsonSize(value, limits.value) === undefined) {
      return console.error('whit: a snapshot that is not a JSON value within the size limit was not sent')
    }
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

  async function run(connection: Connection, opId: string, first: number, command: Command) {
    const written = new Set<string>()
    /** What the transaction saw of this opId, if it got to look. */
    let earlier: 'none' | 'found' | undefined
    let reply: CoreMessage
    try {
      if (state !== 'active') return
      // This copy comes long after the tab first sent the command, or the clock
      // moved. The record of the first copy may be too old to find by now, so
      // applying this one could apply the command twice. Only look.
      if (Math.abs(clock() - first) > retention / 2) {
        const known = fateOf(await storage.read([OPS_ROW(opId)], rows => rows.get(OPS, opId)))
        // Whatever follows, the core cannot say that the command was not applied.
        earlier = 'found'
        if (!known) throw new Error('the command was first sent too long ago to apply it now')
        return post(connection, answer(opId, known))
      }
      const fate = await storage.write(generation, [OPS_ROW(opId), ...own(model.writes(command))], tx => {
        // The record and the change commit together, so a command sent again finds what became of it.
        const known = fateOf(tx.get(OPS, opId))
        earlier = known ? 'found' : 'none'
        if (known) return known
        const value: unknown = model.apply({
          get(table, key) { reserved(table); return tx.get(table, key) },
          all(table) { reserved(table); return tx.all(table) },
          put(table, key, value) { reserved(table); written.add(table); tx.put(table, key, value) },
          delete(table, key) { reserved(table); written.add(table); tx.delete(table, key) }
        }, command) ?? null
        if (jsonSize(value, limits.value) === undefined) {
          throw new Error('the result is not a JSON value within the size limit')
        }
        const fate: Fate = { at: clock(), value }
        tx.put(OPS, opId, fate)
        return fate
      })
      reply = answer(opId, fate)
    } catch (error) {
      // A core of an older generation says nothing. The tab asks the next one.
      if (named(error) === 'StaleGeneration') return void retire('superseded')
      written.clear()
      if (earlier === 'none') {
        // "Not applied" is a promise that it never will be. Record it first, so that
        // a copy of the command that comes later is refused too. If that cannot be
        // written, nothing is decided.
        reply = await refuse(opId, brief(error)).catch(failed => {
          if (named(failed) === 'StaleGeneration') throw failed
          return { type: 'result', opId, ok: false, applied: null, error: brief(error) } satisfies CoreMessage
        })
      } else {
        // Without a look, all that is known is that this attempt wrote nothing.
        reply = {
          type: 'result', opId, ok: false, applied: earlier === undefined ? 'untouched' : null, error: brief(error)
        }
      }
    } finally {
      connection.running.delete(opId)
    }
    if (written.size) {
      for (const entry of [...queries.values()]) {
        if (entry.needs.some(need => written.has(need.table))) await refresh(entry).catch(stale)
      }
      tell({ type: 'changed', instance, tables: [...written] })
    }
    post(connection, reply)
  }

  /** Record that a command is refused, unless it has a fate by now, and answer with what the record says. */
  async function refuse(opId: string, reason: string) {
    const fate = await storage.write(generation, [OPS_ROW(opId)], tx => {
      const known = fateOf(tx.get(OPS, opId))
      if (known) return known
      const fate: Fate = { at: clock(), refused: reason }
      tx.put(OPS, opId, fate)
      return fate
    })
    return answer(opId, fate)
  }

  function receive(connection: Connection, data: unknown) {
    const message = readTabMessage(data, limits)
    if (!message) {
      // A command with a body the core cannot take still gets an answer. This attempt did nothing.
      const opId = connection.tab === undefined ? undefined : refusedCommand(data)
      if (opId !== undefined) {
        post(connection, {
          type: 'result', opId, ok: false, applied: 'untouched',
          error: 'the command is not a JSON value within the size limit'
        })
      }
      return console.warn('whit: a malformed message from a tab was ignored')
    }
    if (message.type === 'hello') {
      if (message.protocol !== PROTOCOL || message.account !== account) {
        return post(connection, { type: 'retired', reason: 'outdated' })
      }
      // This tab would send a command again for longer than the core can vouch for its record.
      if (message.deadline > deadline) return post(connection, { type: 'retired', reason: 'mismatched' })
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
      case 'command': {
        const { opId, first, command } = message
        // The tab asks again for a reply that is still to come.
        if (connection.running.has(opId)) return
        const refusal = state !== 'active' ? 'another core holds the account'
          : !accepts(model.isCommand, command) ? 'the model does not know this command'
          : connection.running.size >= limits.pending ? 'too many commands are waiting'
          : undefined
        // Nothing was looked up, so this does not say whether an earlier core applied it.
        if (refusal) return post(connection, { type: 'result', opId, ok: false, error: refusal, applied: 'untouched' })
        connection.running.add(opId)
        return void queue(() => run(connection, opId, first, command as Command).catch(stale))
      }
      case 'inquire':
        return state === 'active' ? inquire(connection, message.opId) : undefined
      case 'settled':
        return state === 'active' ? settle(message.opIds) : undefined
      case 'visible':
        connection.visible = message.visible
        if (message.visible) for (const subscription of connection.subscriptions.values()) deliver(subscription)
        return environmentChanged()
      case 'online':
        online = message.online
        return environmentChanged()
      case 'ping':
        // The tab is back. While this core waits, ask whether the holder still answers.
        probe()
        return post(connection, { type: 'pong', id: message.id })
    }
  }

  async function retire(reason: Retired) {
    if (state === 'stopped') return
    state = 'stopped'
    retired = reason
    clearTimeout(silence)
    clearInterval(sweeping)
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
      const connection: Connection = { port, visible: false, subscriptions: new Map(), running: new Set() }
      connections.add(connection)
      port.onmessage = ({ data }: MessageEvent) => {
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
