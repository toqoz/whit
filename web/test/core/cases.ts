import type { Storage } from '../../whit-core.js'
import { startCore } from '../../whit-core.js'
import { memoryStorage, storageOn } from '../../whit-core-memory.js'
import { channelName, coreLock, PROTOCOL, tabLock, type CoreMessage } from '../../whit-core-protocol.js'
import { openTab, type CoreError } from '../../whit-core-tab.js'
import { notes, type Note } from './notes.js'
import { deferred, gated, sleep, until, world } from './world.js'

const append = (id: string, text: string) => ({ append: { id, text } })
const failure = (error: CoreError) => ({ reason: error.reason, applied: String(error.applied) })
const text = (result: { text: string }) => result.text

/** A tab's name, with the lock a core takes as the sign that the tab is open. */
function holdTab(account: string) {
  const tab = crypto.randomUUID()
  void navigator.locks.request(tabLock(account, tab), () => new Promise(() => {}))
  return tab
}

/** A core loses the lock while it opens the storage, stopped at `at`. It must not advance the generation later. */
export async function stolenWhileOpening(at: 'generation' | 'open') {
  const w = world()
  const gate = deferred()
  w.tab(w.start({ storage: storageOn(gated(w.disk, call => call === at ? gate.promise : undefined)) }))
  await sleep(150)
  const b = w.tab(w.start({ steal: true }))
  const state = await until(b, 'active')
  const generation = b.status.getSnapshot().generation
  const first = await b.send<{ text: string }>(append('n', 'x'))
  gate.resolve()
  await sleep(150)
  const second = await b.send<{ text: string }>(append('n', 'y'))
  const result = {
    state, first: first.text, second: second.text,
    same: b.status.getSnapshot().generation === generation,
    stored: await w.disk.generation() === generation,
    stops: w.stops.map(([address, reason]) => `${address} ${reason}`)
  }
  w.close()
  return result
}


/** A refusal by the model is still "not applied". */
export async function refusedByModel() {
  const w = world()
  const tab = w.tab(w.start())
  const result = await tab.send({ ...append('n', 'x'), refuse: true }).catch(failure)
  w.close()
  return result
}

/** An old and a new build both wait for the account. The new one must get it. */
export async function bothWaiting(order: number[]) {
  const w = world({ holderTimeout: 10_000 })
  const gate = deferred()
  void navigator.locks.request(coreLock(w.account), () => gate.promise)
  const tabs = new Map<number, ReturnType<typeof w.tab>>()
  for (const build of order) {
    tabs.set(build, w.tab(w.start({ build })))
    await sleep(100)
  }
  gate.resolve()
  const result = [await until(tabs.get(2)!, 'active', 1500), await until(tabs.get(1)!, 'outdated', 1500)]
  w.close()
  return result
}

/** The tab is hidden when it connects and shown before the core answers. */
export async function shownWhileConnecting() {
  let visibility: DocumentVisibilityState = 'hidden'
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => visibility })
  const w = world()
  const gate = deferred()
  let environment = { foreground: false, online: true }
  const tab = w.tab(w.start({
    storage: storageOn(gated(w.disk, call => call === 'open' ? gate.promise : undefined)),
    onEnvironment: next => { environment = next }
  }))
  await sleep(100)
  visibility = 'visible'
  document.dispatchEvent(new Event('visibilitychange'))
  gate.resolve()
  await until(tab, 'active')
  const list = tab.source<Note[] | undefined>({ list: '' }, undefined)
  const first = deferred()
  list.subscribe(first.resolve)
  await first.promise
  await tab.send(append('n', 'x'))
  await sleep(100)
  const result = { foreground: environment.foreground, list: list.getSnapshot() }
  w.close()
  delete (document as { visibilityState?: unknown }).visibilityState
  return result
}

/** A command sent from a status listener must not pass one that was already waiting. */
export async function orderAtWelcome() {
  const w = world()
  const gate = deferred()
  const tab = w.tab(w.start({ storage: storageOn(gated(w.disk, call => call === 'open' ? gate.promise : undefined)) }))
  const a = tab.send<{ text: string }>(append('n', 'A'))
  let b: Promise<{ text: string }> | undefined
  tab.status.subscribe(() => {
    if (tab.status.getSnapshot().state === 'active') b ??= tab.send<{ text: string }>(append('n', 'B'))
  })
  gate.resolve()
  const result = { a: (await a).text, b: (await b!).text, stored: await w.text('n') }
  w.close()
  return result
}


/** A tab refuses what it cannot send, and leaves no promise waiting. */
export async function tabLimits() {
  const w = world()
  const gate = deferred()
  const address = w.start({ storage: storageOn(gated(w.disk, call => call === 'open' ? gate.promise : undefined)) })
  const tab = w.tab(address, { limits: { json: 1000, pending: 2, subscriptions: 2 } })
  const cyclic: Record<string, unknown> = {}
  cyclic.self = cyclic
  const refused = []
  for (const command of [{ big: 1n }, cyclic, undefined, append('n', 'x'.repeat(2000))]) {
    refused.push(await tab.send(command).then(() => 'sent', failure))
  }
  const waiting = [tab.send(append('n', 'a')), tab.send(append('n', 'b'))]
  const third = await tab.send(append('n', 'c')).then(() => 'sent', failure)
  const sources = [1, 2, 3].map(n => tab.source({ list: String(n) }, undefined))
  const subscribed = sources.map(source => {
    try {
      source.subscribe(() => {})
      return 'subscribed'
    } catch (error) {
      return (error as Error).name
    }
  })
  let query = ''
  try {
    tab.source({ list: 'x'.repeat(2000) }, undefined)
  } catch (error) {
    query = (error as Error).name
  }
  gate.resolve()
  await Promise.all(waiting)
  const result = { refused, third, subscribed, query, stored: await w.text('n') }
  w.close()
  return result
}



/** A core that was robbed and has not noticed still claims the account. The holder must not believe it. */
export async function staleClaim() {
  const w = world()
  const tab = w.tab(w.start())
  await until(tab, 'active')
  const generation = tab.status.getSnapshot().generation
  const channel = new BroadcastChannel(channelName(w.account))
  channel.postMessage({ type: 'held', instance: crypto.randomUUID(), build: 1, address: 'gone' })
  await sleep(200)
  const sent = await tab.send<{ text: string }>(append('n', 'x'))
  const result = {
    text: sent.text, same: tab.status.getSnapshot().generation === generation, stops: w.stops.length
  }
  channel.close()
  w.close()
  return result
}



/** A holder stops answering. An old claim of its that arrives late must not count as its answer now. */
export async function lateClaim() {
  const w = world({ shared: false, holderTimeout: 100 })
  const a = w.start()
  const first = w.tab(a)
  await until(first, 'active')
  const channel = new Channel(channelName(w.account))
  const claims: unknown[] = []
  channel.onmessage = ({ data }) => { if (data.type === 'held') claims.push(data) }
  const second = w.tab(w.start())
  const before = await until(second, 'elsewhere')
  w.mute(a)
  // The tab is shown again, which makes its core ask the holder.
  document.dispatchEvent(new Event('visibilitychange'))
  await sleep(20)
  channel.postMessage(claims[0])
  const after = await until(second, 'active', 1000)
  channel.close()
  w.close()
  return { before, claims: claims.length > 0, after }
}
const Channel = Object.getPrototypeOf(globalThis.BroadcastChannel) as typeof BroadcastChannel

/**
 * A write fails and the core says "not applied". Before that reply arrives,
 * the tab has sent the command again, and the storage works by then. The
 * refusal is on record, so the later copy is refused too.
 */
export async function refusalCrossesResend() {
  const w = world()
  let failing = true
  const inner = storageOn(w.disk)
  const storage: Storage = {
    ...inner,
    write(generation, needs, change) {
      return inner.write(generation, needs, tx => {
        const result = change(tx)
        if (failing && needs.some(need => need.table === 'notes')) {
          failing = false
          throw new Error('disk full')
        }
        return result
      })
    }
  }
  const tab = w.tab(w.start({ storage }), {
    timeout: 150, delay: message => message.type === 'result' ? 300 : 0
  })
  await until(tab, 'active')
  const sent = await tab.send<{ text: string }>(append('n', 'x')).then(result => result.text, failure)
  await sleep(400)
  const result = { sent, stored: await w.text('n') ?? null }
  w.close()
  return result
}


/** Every refusal arrives later than the tab waits before it sends again. The promise must still settle. */
export async function lateRefusals() {
  const w = world()
  const tab = w.tab(w.start(), { timeout: 80, delay: message => message.type === 'result' ? 210 : 0 })
  await until(tab, 'active')
  const result = await Promise.race([
    tab.send({ ...append('n', 'x'), refuse: true }).then(() => 'resolved', failure),
    sleep(2000).then(() => 'still waiting')
  ])
  w.close()
  return result
}

/** A model's own check that throws is a command the core did not handle. */
export async function checkThrows() {
  const account = `throws-${crypto.randomUUID()}`
  const core = startCore({
    account, build: 1, storage: memoryStorage(), holderTimeout: 50,
    model: { ...notes, isCommand: value => (value as { append: object }).append !== undefined }
  })
  const tab = openTab({
    account, timeout: 30_000, deadline: 300_000,
    host: {
      open() {
        const { port1, port2 } = new MessageChannel()
        core.connect(port2)
        return { port: port1, close: () => port1.close() }
      }
    }
  })
  await until(tab, 'active')
  const result = await Promise.race([
    tab.send(null).then(() => 'resolved', failure),
    sleep(1000).then(() => 'still waiting')
  ])
  tab.close()
  return result
}










/** A raw port to a core, as a tab that has said hello and has its sender's number. */
async function rawTab(w: ReturnType<typeof world>, core: ReturnType<ReturnType<typeof world>['core']>) {
  const { port1, port2 } = new MessageChannel()
  const seen: string[] = []
  let sender = 0
  port1.onmessage = ({ data }: MessageEvent<CoreMessage>) => {
    if (data.type === 'sender') sender = data.sender
    else seen.push(data.type === 'result'
      ? `result ${data.seq} ${data.ok ? `ok ${(data.value as { text: string }).text}` : `applied=${data.applied}${data.gone ? ' gone' : ''}`}`
      : data.type)
  }
  core.connect(port2)
  const tab = holdTab(w.account)
  const hello = { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: true, online: true }
  return {
    port: port1, seen, tab, hello,
    sender: () => sender,
    async register() {
      port1.postMessage(hello)
      await sleep(100)
      port1.postMessage({ type: 'register' })
      while (!sender) await sleep(10)
      return sender
    }
  }
}

/** The reply is lost, and the storage fails when the command comes again. The tab must not hear "not applied". */
export async function resentIntoFailure() {
  const w = world()
  const faults = { drop: true, fail: false }
  const inner = storageOn(w.disk)
  const storage: Storage = {
    ...inner,
    write: (...args) => faults.fail ? Promise.reject(new Error('disk full')) : inner.write(...args)
  }
  const tab = w.tab(w.start({ storage }), { drop: message => faults.drop && message.type === 'result' })
  await until(tab, 'active')
  const sent = tab.send<{ text: string }>(append('n', 'x')).then(text, error => error as CoreError)
  while (await w.text('n') !== 'x') await sleep(10)
  faults.drop = false
  faults.fail = true
  w.start({ storage, steal: true })
  const first = await sent as CoreError
  const stored = await w.text('n')
  faults.fail = false
  const again = await tab.send<{ text: string }>(append('n', 'x'), first.opId).then(text, failure)
  const result = { first: failure(first), stored, again, after: await w.text('n') }
  w.close()
  return result
}

/** Whatever arrives on a port, the core answers only well-formed messages within its limits. */
export async function malformed() {
  const w = world()
  const raw = await rawTab(w, w.core(w.start({ limits: { json: 1000 } })))
  const sender = await raw.register()
  const command = (seq: unknown, more: object = {}) => ({ type: 'command', sender, seq, command: append('n', 'x'), ...more })
  for (const message of [
    null, 'hello', 7, {}, { type: 'hello' }, { ...raw.hello, tab: 5 }, { ...raw.hello, visible: 'yes' },
    { type: 'subscribe', id: '1', query: { list: '' } },
    { type: 'subscribe', id: 1.5, query: { list: '' } },
    { type: 'subscribe', id: 2, query: { list: 'x'.repeat(2000) } },
    { type: 'unsubscribe' }, { type: 'visible', visible: 1 }, { type: 'online' },
    { type: 'ping', id: Number.NaN }, { type: 'unknown' },
    command('1'), command(0), command(1.5), command(1, { sender: '1' }), command(1, { settled: -1 }),
    command(1, { command: undefined }),
    command(2, { command: append('n', Number.NaN as unknown as string) }),
    command(3, { command: append('n', 5 as unknown as string) }),
    command(4, { command: append('n', 'x'.repeat(2000)) }),
    { type: 'settled', sender }, { type: 'settled', sender, seq: 1.5 }, { type: 'inquire', sender },
    command(5),
    { type: 'ping', id: 1 }
  ]) raw.port.postMessage(message)
  await sleep(200)
  const result = { seen: raw.seen, stored: await w.text('n') }
  raw.port.close()
  w.close()
  return result
}

/** What the core says about each number of a sender, whoever posts it and however often. */
export async function senderNumbers() {
  const w = world()
  const core = w.core(w.start())
  const raw = await rawTab(w, core)
  const sender = await raw.register()
  const post = (seq: number, text: string, from = sender) =>
    raw.port.postMessage({ type: 'command', sender: from, seq, command: append('n', text) })
  post(2, 'b')                     // applied, and number 1 is passed over
  post(1, 'a')                     // passed over: never applied
  post(2, 'b')                     // the same command again: the same result
  post(2, 'other')                 // still the same command, whatever it carries now
  await sleep(150)
  raw.port.postMessage({ type: 'settled', sender, seq: 2 })
  post(2, 'b')                     // no answer is kept any more
  post(3, 'c')                     // the next one
  post(1, 'a', sender + 7)         // no such sender
  await sleep(150)
  // Another tab posts for the same sender: the same command, not a new one.
  const other = await rawTab(w, core)
  await other.register()
  other.port.postMessage({ type: 'command', sender, seq: 3, command: append('n', 'c') })
  other.port.postMessage({ type: 'inquire', sender, seq: 3 })
  other.port.postMessage({ type: 'inquire', sender, seq: 9 })
  await sleep(150)
  const result = { seen: raw.seen.slice(1), other: other.seen.slice(1), stored: await w.text('n') }
  raw.port.close()
  other.port.close()
  w.close()
  return result
}

/** Times are whole milliseconds above zero, for the tab and for the core. */
export function badTimeouts() {
  const tried = (start: () => unknown) => {
    try {
      start()
      return 'started'
    } catch (error) {
      return (error as Error).name
    }
  }
  const host = { open: () => { throw new Error('opened') } }
  const values = [Number.NaN, 0, -1, Number.POSITIVE_INFINITY, 400.5, '400' as unknown as number]
  const core = (options: object) => tried(() => startCore({
    account: `bad-${crypto.randomUUID()}`, build: 1, storage: memoryStorage(), model: notes, ...options
  }))
  return {
    timeout: values.map(timeout => tried(() => openTab({ account: 'bad', host, timeout }))),
    deadline: values.map(deadline => tried(() => openTab({ account: 'bad', host, deadline }))),
    holderTimeout: values.map(holderTimeout => core({ holderTimeout })),
    retention: values.map(retention => core({ retention }))
  }
}

/** The core refuses more commands from one tab than it may keep waiting. */
export async function corePending() {
  const w = world()
  const gate = deferred()
  const raw = await rawTab(w, w.core(w.start({
    limits: { pending: 2 },
    storage: storageOn(gated(w.disk, call => call === 'commit' && closed ? gate.promise : undefined))
  })))
  let closed = false
  const sender = await raw.register()
  closed = true
  for (const [i, text] of ['a', 'b', 'c'].entries()) {
    raw.port.postMessage({ type: 'command', sender, seq: i + 1, command: append('n', text) })
  }
  await sleep(100)
  const early = raw.seen.slice(1)
  gate.resolve()
  await sleep(200)
  const result = { early, seen: raw.seen.slice(1), stored: await w.text('n') }
  raw.port.close()
  w.close()
  return result
}

/** The reply is lost and the tab ends up second. Asking again must not turn "unknown" into "not applied". */
export async function unknownStaysUnknown() {
  const w = world({ shared: false })
  let drop = true
  const tab = w.tab(w.start(), { drop: message => drop && message.type === 'result' })
  await until(tab, 'active')
  const sent = tab.send<{ text: string }>(append('n', 'X')).then(text, error => error as CoreError)
  while (await w.text('n') !== 'X') await sleep(10)
  drop = false
  const other = w.tab(w.start({ steal: true }))
  await until(other, 'active')
  const first = await sent as CoreError
  await until(tab, 'elsewhere')
  const again = await tab.send<{ text: string }>(append('n', 'X'), first.opId).then(text, failure)
  // The tab that holds the account can ask for it.
  const there = await other.send<{ text: string }>(append('n', 'X'), first.opId).then(text, failure)
  const result = { first: failure(first), again, there, stored: await w.text('n') }
  w.close()
  return result
}

/**
 * The core cannot post its reply. It says that it cannot say, the tab asks
 * again, and the promise settles at the command's deadline if never sooner.
 */
export async function replyCannotBePosted() {
  const w = world()
  let fail = true
  const seen: string[] = []
  const tab = w.tab(w.start({ failPost: message => fail && message.type === 'result' && message.ok }), {
    timeout: 100, deadline: 700,
    drop(message) {
      if (message.type === 'result' && !message.ok) seen.push(String(message.applied))
      return false
    }
  })
  await until(tab, 'active')
  const first = await tab.send<{ text: string }>(append('n', 'B')).then(text, error => error as CoreError) as CoreError
  fail = false
  const again = await tab.send<{ text: string }>(append('n', 'B'), first.opId).then(text, failure)
  const result = {
    first: failure(first), again, stored: await w.text('n'), state: tab.status.getSnapshot().state,
    cannotSay: seen.length > 1 && seen.every(applied => applied === 'null')
  }
  w.close()
  return result
}

/**
 * A tab does not learn what became of its command. Another tab asks with
 * the opId and gets the result. Later the first tab has it too and needs no
 * more answers. A third that asks after that, losing every reply, sends the
 * command again and again. It must stay applied once, and nobody may hear
 * "not applied", also when the storage fails at that moment.
 */
export async function retriedByAnotherTab(failing: boolean) {
  const w = world()
  const faults = { drop: true, fail: false }
  const inner = storageOn(w.disk)
  const storage: Storage = {
    ...inner,
    write(generation, needs, change) {
      return inner.write(generation, needs, tx => {
        const result = change(tx)
        if (faults.fail) {
          faults.fail = false
          throw new Error('disk full')
        }
        return result
      })
    }
  }
  const address = w.start({ storage })
  const first = w.tab(address, { timeout: 100, deadline: 300, drop: message => faults.drop && message.type === 'result' })
  const second = w.tab(address)
  const third = w.tab(address, { timeout: 100, deadline: 900, drop: message => message.type === 'result' })
  await Promise.all([first, second, third].map(tab => until(tab, 'active')))
  const lost = await first.send<{ text: string }>(append('n', 'X')).then(text, error => error as CoreError) as CoreError
  const other = await second.send<{ text: string }>(append('n', 'X'), lost.opId).then(text, failure)
  faults.drop = false
  const own = await first.send<{ text: string }>(append('n', 'X'), lost.opId).then(text, failure)
  // The first tab has its outcome now, and tells the core with its next command.
  const next = await first.send<{ text: string }>(append('n', 'Y')).then(text, failure)
  faults.fail = failing
  const late = await third.send<{ text: string }>(append('n', 'X'), lost.opId).then(text, failure)
  const result = { lost: failure(lost), other, own, next, late, stored: await w.text('n') }
  w.close()
  return result
}

/** Limits that are not whole numbers above zero are refused at the start, by the tab and by the core. */
export function badLimits() {
  const tried = (start: () => unknown) => {
    try {
      start()
      return 'started'
    } catch (error) {
      return (error as Error).name
    }
  }
  const host = { open: () => { throw new Error('opened') } }
  const values = [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, '8' as unknown as number]
  return {
    tab: values.map(pending => tried(() => openTab({ account: 'bad', host, limits: { pending } }))),
    core: values.map(pending => tried(() => startCore({
      account: `bad-${crypto.randomUUID()}`, build: 1, storage: memoryStorage(), model: notes, limits: { pending }
    })))
  }
}

/**
 * The core's clock, which only decides when a sender that sent nothing is
 * retired. Whatever it does, a command is applied once. After `move` the
 * core sweeps, and the tab asks about a command whose reply it lost.
 */
export async function clocks(move: 'short of the retention' | 'past the retention' | 'past it and back') {
  let now = 1_000_000
  const w = world()
  const address = w.start({ retention: 1000, now: () => now })
  let drop = true
  const tab = w.tab(address, { timeout: 100, deadline: 300, drop: message => drop && message.type === 'result' })
  await until(tab, 'active')
  const lost = await tab.send<{ text: string }>(append('n', 'X')).then(text, error => error as CoreError) as CoreError
  drop = false
  now += move === 'short of the retention' ? 999 : 5000
  // The core sweeps when a tab closes.
  const passing = w.tab(address)
  await until(passing, 'active')
  passing.close()
  await sleep(150)
  if (move === 'past it and back') now -= 5000
  const again = await tab.send<{ text: string }>(append('n', 'X'), lost.opId).then(text, failure)
  // A new command goes out under a new number if the old sender is gone.
  const next = await tab.send<{ text: string }>(append('n', 'Y')).then(text, failure)
  const result = { lost: failure(lost), again, next, stored: await w.text('n') }
  w.close()
  return result
}

/** A command does not wait for ever: it has a deadline, and the caller can cancel it. */
export async function deadlines() {
  const w = world()
  const silent = openTab({
    account: w.account, timeout: 50, deadline: 300,
    host: { open: () => ({ port: new MessageChannel().port1, close() {} }) }
  })
  const unanswered = await silent.send(append('n', 'x')).catch(error => ({ ...failure(error), opId: String(error.opId) }))
  silent.close()

  let drop = true
  const posts: { type: string; at: number }[] = []
  const tab = w.tab(w.start(), {
    timeout: 100, deadline: 4500, drop: message => drop && message.type === 'result',
    tap: message => { if (message.type === 'command' || message.type === 'inquire') posts.push({ type: message.type, at: Date.now() }) }
  })
  await until(tab, 'active')
  const lost = await tab.send<{ text: string }>(append('n', 'x')).then(text, error => error as CoreError) as CoreError
  const gaps = posts.slice(1).map((post, i) => post.at - posts[i]!.at)
  drop = false
  const again = await tab.send<{ text: string }>(append('n', 'x'), lost.opId).then(text, failure)

  const control = new AbortController()
  const gate = deferred()
  const waiting = w.tab(w.start({ storage: storageOn(gated(w.disk, call => call === 'commit' ? gate.promise : undefined)) }))
  const aborted = new AbortController()
  aborted.abort()
  const already = await waiting.send(append('n', 'y'), undefined, { signal: aborted.signal }).catch(failure)
  const cancelled = waiting.send(append('n', 'z'), undefined, { signal: control.signal }).catch(failure)
  control.abort()
  const result = {
    unanswered, lost: failure(lost), again, stored: await w.text('n'), already, cancelled: await cancelled,
    commands: posts.filter(post => post.type === 'command').length,
    inquiries: posts.filter(post => post.type === 'inquire').length > 0,
    // Each wait is at least twice the one before: 100 ms, 200, 400, 800, 1600. A browser can run a timer late.
    slower: gaps.length >= 5 && gaps.slice(0, 5).every((gap, i) => gap >= 100 * 2 ** i - 20)
  }
  gate.resolve()
  w.close()
  return result
}

/** The core's own tables are not the model's to read or write, also when the model hides that it tried. */
export async function reservedTables() {
  const w = world()
  const address = w.start({
    model: {
      ...notes,
      reads: query => 'senders' in (query as object) ? [{ table: 'whit.senders' }] : notes.reads(query),
      read(rows, query) {
        if ('peek' in (query as object)) {
          try {
            rows.all('whit.senders')
          } catch {}
        }
        return 'senders' in (query as object) ? rows.all('whit.senders').length : notes.read(rows, query)
      },
      isQuery: () => true,
      writes: command => [
        ...notes.writes(command),
        ...('declare' in command ? [{ table: 'whit.senders', key: '1' }] : [])
      ],
      apply(tx, command) {
        const { poke, quietly } = command as { poke?: boolean; quietly?: boolean }
        if (poke) {
          try {
            tx.delete('whit.senders', '1')
          } catch (error) {
            if (!quietly) throw error
          }
        }
        return notes.apply(tx, command)
      }
    }
  })
  const tab = w.tab(address)
  await until(tab, 'active')
  const once = (await tab.send<{ text: string }>(append('n', 'X'))).text
  const listed = tab.source<unknown>({ senders: true }, 'nothing')
  const peeked = tab.source<unknown>({ list: '', peek: true }, 'nothing')
  listed.subscribe(() => {})
  peeked.subscribe(() => {})
  const declared = await tab.send({ ...append('n', '1'), declare: true, poke: true }).catch(failure)
  const loudly = await tab.send({ ...append('n', '2'), poke: true }).catch(failure)
  const quietly = await tab.send({ ...append('n', '3'), poke: true, quietly: true }).catch(failure)
  const after = (await tab.send<{ text: string }>(append('n', 'Y'))).text
  await sleep(100)
  const result = {
    once, declared, loudly, quietly, after, stored: await w.text('n'),
    listed: listed.getSnapshot(), peeked: peeked.getSnapshot()
  }
  w.close()
  return result
}

/** While a tab has no core, a command that is due to be sent again does not spin a timer. */
export async function idleTimers() {
  const w = world()
  let drop = false
  const tab = w.tab(w.start(), { timeout: 40, deadline: 450, drop: () => drop })
  await until(tab, 'active')
  await tab.send(append('n', 'a'))
  drop = true
  const timer = globalThis.setTimeout
  let immediate = 0
  globalThis.setTimeout = ((handler: TimerHandler, ms?: number, ...rest: unknown[]) => {
    if (!ms) immediate++
    return timer(handler, ms, ...rest)
  }) as typeof setTimeout
  const sent = await tab.send(append('n', 'x')).catch(failure)
  globalThis.setTimeout = timer
  w.close()
  return { sent, few: immediate < 5 }
}

/** A rejection names the command, so that it can be asked about again. */
export async function opIdOnError() {
  const w = world()
  let drop = true
  const tab = w.tab(w.start(), { timeout: 100, deadline: 300, drop: message => drop && message.type === 'result' })
  await until(tab, 'active')
  const error = await tab.send(append('n', 'x')).catch(error => error as CoreError) as CoreError
  drop = false
  const again = await tab.send<{ text: string }>(append('n', 'x'), error.opId).then(text, failure)
  let foreign = ''
  try {
    void tab.send(append('n', 'x'), 'my-own-id')
  } catch (thrown) {
    foreign = (thrown as Error).name
  }
  const result = { applied: String(error.applied), named: /^\d+\.\d+$/.test(error.opId ?? ''), again, foreign, stored: await w.text('n') }
  w.close()
  return result
}
