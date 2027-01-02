import type { Storage } from '../../whit-core.js'
import { startCore } from '../../whit-core.js'
import { memoryStorage, storageOn } from '../../whit-core-memory.js'
import { channelName, coreLock, PROTOCOL, tabLock, type CoreMessage } from '../../whit-core-protocol.js'
import { openTab, type CoreError } from '../../whit-core-tab.js'
import { notes, type Note } from './notes.js'
import { deferred, gated, sleep, until, world } from './world.js'

const append = (id: string, text: string) => ({ append: { id, text } })
const failure = (error: CoreError) => ({ reason: error.reason, applied: String(error.applied) })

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
  const sent = tab.send<{ text: string }>(append('n', 'x'), 'once').then(result => result.text, failure)
  while (await w.text('n') !== 'x') await sleep(10)
  faults.drop = false
  faults.fail = true
  w.start({ storage, steal: true })
  const first = await sent
  const stored = await w.text('n')
  faults.fail = false
  const again = await tab.send<{ text: string }>(append('n', 'x'), 'once').then(result => result.text, failure)
  const result = { first, stored, again, after: await w.text('n') }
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

/** Whatever arrives on a port, the core answers only well-formed messages within its limits. */
export async function malformed() {
  const w = world()
  const core = w.core(w.start({ limits: { json: 1000, settled: 2 } }))
  const { port1, port2 } = new MessageChannel()
  const seen: string[] = []
  port1.onmessage = ({ data }: MessageEvent<CoreMessage>) => seen.push(
    data.type === 'result' ? `result ${data.opId} ${data.ok ? 'ok' : `applied=${data.applied}`}` : data.type)
  core.connect(port2)
  const tab = holdTab(w.account)
  const command = (opId: unknown, more: object = {}) =>
    ({ type: 'command', opId, first: Date.now(), command: append('n', 'x'), ...more })
  for (const message of [
    null, 'hello', 7, {}, { type: 'hello' },
    { type: 'subscribe', id: 1, query: { list: '' } },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab: 5, visible: true, online: true },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: 'yes', online: true },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: true, online: true },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: true, online: true, deadline: 1000 }
  ]) port1.postMessage(message)
  await sleep(100)
  for (const message of [
    { type: 'subscribe', id: '1', query: { list: '' } },
    { type: 'subscribe', id: 1.5, query: { list: '' } },
    { type: 'subscribe', id: 2, query: { list: 'x'.repeat(2000) } },
    { type: 'unsubscribe' },
    { type: 'visible', visible: 1 },
    { type: 'online' },
    { type: 'ping', id: Number.NaN },
    { type: 'unknown' },
    command(5),
    command(''),
    command('absent', { command: undefined }),
    command('nan', { command: append('n', Number.NaN as unknown as string) }),
    command('number', { command: append('n', 5 as unknown as string) }),
    command('large', { command: append('n', 'x'.repeat(2000)) }),
    { type: 'settled', opIds: ['a', 'b', 'c'] },
    { type: 'settled', opIds: [1] },
    { type: 'settled' },
    command('good'),
    { type: 'ping', id: 1 }
  ]) port1.postMessage(message)
  await sleep(200)
  const result = { seen, stored: await w.text('n') }
  port1.close()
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

/** Timeouts that are not a positive, finite time are refused at the start. */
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
  const core = (holderTimeout: number) => tried(() => startCore({
    account: `bad-${crypto.randomUUID()}`, build: 1, storage: memoryStorage(), model: notes, holderTimeout
  }))
  return {
    tab: [Number.NaN, 0, -1, Number.POSITIVE_INFINITY].map(timeout =>
      tried(() => openTab({ account: 'bad', host, timeout }))),
    core: [Number.NaN, 0, -1, Number.POSITIVE_INFINITY].map(core)
  }
}

/** The core refuses more commands from one tab than it may keep waiting. */
export async function corePending() {
  const w = world()
  const gate = deferred()
  const core = w.core(w.start({
    limits: { pending: 2 },
    storage: storageOn(gated(w.disk, call => call === 'commit' ? gate.promise : undefined))
  }))
  const { port1, port2 } = new MessageChannel()
  const seen: string[] = []
  port1.onmessage = ({ data }: MessageEvent<CoreMessage>) => {
    if (data.type === 'result') seen.push(`${data.opId} ${data.ok ? 'ok' : `applied=${data.applied}`}`)
  }
  core.connect(port2)
  port1.postMessage({
    type: 'hello', protocol: PROTOCOL, account: w.account, tab: holdTab(w.account), visible: true, online: true,
    deadline: 1000
  })
  await sleep(100)
  for (const opId of ['a', 'b', 'c']) {
    port1.postMessage({ type: 'command', opId, first: Date.now(), command: append('n', opId) })
  }
  await sleep(100)
  const early = [...seen]
  gate.resolve()
  await sleep(200)
  const result = { early, seen, stored: await w.text('n') }
  port1.close()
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

/** The reply is lost and the tab ends up second. Asking again must not turn "unknown" into "not applied". */
export async function unknownStaysUnknown() {
  const w = world({ shared: false })
  let drop = true
  const tab = w.tab(w.start(), { drop: message => drop && message.type === 'result' })
  await until(tab, 'active')
  const sent = tab.send<{ text: string }>(append('n', 'X'), 'retry').then(result => result.text, failure)
  while (await w.text('n') !== 'X') await sleep(10)
  drop = false
  const other = w.tab(w.start({ steal: true }))
  await until(other, 'active')
  const first = await sent
  await until(tab, 'elsewhere')
  const again = await tab.send<{ text: string }>(append('n', 'X'), 'retry').then(result => result.text, failure)
  const result = { first, again, stored: await w.text('n') }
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
  const first = await tab.send<{ text: string }>(append('n', 'B'), 'post').then(result => result.text, failure)
  fail = false
  const again = await tab.send<{ text: string }>(append('n', 'B'), 'post').then(result => result.text, failure)
  const result = {
    first, again, stored: await w.text('n'), state: tab.status.getSnapshot().state,
    cannotSay: seen.length > 1 && seen.every(applied => applied === 'null')
  }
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

/**
 * A tab waits for a reply that was lost. Another tab sends the same opId,
 * gets the result and says so. The first tab's command, sent again, must
 * find that it was applied, whether or not the storage works at that moment.
 */
export async function settledByAnotherTab(failing: boolean) {
  const w = world()
  const faults = { drop: true, fail: false }
  const inner = storageOn(w.disk)
  const storage: Storage = {
    ...inner,
    write(generation, needs, change) {
      return inner.write(generation, needs, tx => {
        const result = change(tx)
        if (faults.fail && needs.some(need => need.table === 'notes')) {
          faults.fail = false
          throw new Error('disk full')
        }
        return result
      })
    }
  }
  const address = w.start({ storage })
  const first = w.tab(address, { timeout: 300, drop: message => faults.drop && message.type === 'result' })
  const second = w.tab(address)
  await Promise.all([until(first, 'active'), until(second, 'active')])
  const waiting = first.send<{ text: string }>(append('n', 'X'), 'k').then(result => result.text, failure)
  while (await w.text('n') !== 'X') await sleep(10)
  const other = await second.send<{ text: string }>(append('n', 'X'), 'k').then(result => result.text, failure)
  // The second tab has told the core that it has the result.
  await sleep(100)
  faults.drop = false
  faults.fail = failing
  const result = { other, first: await waiting, stored: await w.text('n') }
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
    tab: values.map(settled => tried(() => openTab({ account: 'bad', host, limits: { settled } }))),
    core: values.map(pending => tried(() => startCore({
      account: `bad-${crypto.randomUUID()}`, build: 1, storage: memoryStorage(), model: notes, limits: { pending }
    })))
  }
}

/** What became of a command is kept for the retention, to the millisecond, and swept while the core runs. */
export async function retention() {
  let now = 1_000_000
  const w = world()
  const address = w.start({ retention: 1000, deadline: 400, now: () => now })
  const ask = async () => {
    const tab = w.tab(address, { retention: 1000, deadline: 400, now: () => now })
    await until(tab, 'active')
    return tab.send<{ text: string }>(append('n', 'X'), 'k').then(result => result.text, failure)
  }
  const first = await ask()
  await sleep(100)
  now += 999
  const before = await ask()
  now += 1
  // No sweep has run. The record is too old all the same.
  const after = await ask()
  now += 5000
  await sleep(1300)
  const result = {
    first, before, after, stored: await w.text('n'),
    kept: (await w.disk.read([{ table: 'whit.ops' }])).length
  }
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
  const unanswered = await silent.send(append('n', 'x')).catch(failure)
  silent.close()

  let drop = true
  const posts: { type: string; at: number }[] = []
  const tab = w.tab(w.start(), {
    timeout: 100, deadline: 4500, drop: message => drop && message.type === 'result',
    tap: message => { if (message.type === 'command' || message.type === 'inquire') posts.push({ type: message.type, at: Date.now() }) }
  })
  await until(tab, 'active')
  const lost = await tab.send<{ text: string }>(append('n', 'x'), 'd').then(result => result.text, failure)
  const gaps = posts.slice(1).map((post, i) => post.at - posts[i]!.at)
  drop = false
  const again = await tab.send<{ text: string }>(append('n', 'x'), 'd').then(result => result.text, failure)

  const control = new AbortController()
  const gate = deferred()
  const waiting = w.tab(w.start({ storage: storageOn(gated(w.disk, call => call === 'commit' ? gate.promise : undefined)) }))
  const aborted = new AbortController()
  aborted.abort()
  const already = await waiting.send(append('n', 'y'), undefined, { signal: aborted.signal }).catch(failure)
  const cancelled = waiting.send(append('n', 'z'), undefined, { signal: control.signal }).catch(failure)
  control.abort()
  const result = {
    unanswered, lost, again, stored: await w.text('n'), already, cancelled: await cancelled,
    commands: posts.filter(post => post.type === 'command').length,
    inquiries: posts.filter(post => post.type === 'inquire').length > 0,
    // Each wait is at least twice the one before: 100 ms, 200, 400, 800, 1600. A browser can run a timer late.
    slower: gaps.length >= 5 && gaps.slice(0, 5).every((gap, i) => gap >= 100 * 2 ** i - 20)
  }
  gate.resolve()
  w.close()
  return result
}

/**
 * One call of send. Its reply is lost, and before the tab sends the command
 * again the core's clock passes the time it keeps a record. The tab must
 * not make the core apply it a second time.
 */
export async function resendPastRetention(chosen: boolean) {
  let shift = 0
  const w = world()
  let drop = true
  const tab = w.tab(w.start({ retention: 1000, deadline: 400, now: () => Date.now() + shift }), {
    timeout: 100, deadline: 400, retention: 1000, drop: message => drop && message.type === 'result'
  })
  await until(tab, 'active')
  const sent = tab.send<{ text: string }>(append('n', 'X'), chosen ? 'k' : undefined)
    .then(result => result.text, failure)
  while (await w.text('n') !== 'X') await sleep(5)
  shift = 5000
  drop = false
  const result = { sent: await sent, stored: await w.text('n') }
  w.close()
  return result
}

/** A deadline must leave the retention well behind, for the tab and for the core. */
export function badWindows() {
  const tried = (start: () => unknown) => {
    try {
      start()
      return 'started'
    } catch (error) {
      return (error as Error).name
    }
  }
  const host = { open: () => { throw new Error('opened') } }
  const core = (retention: number, deadline: number) => tried(() => startCore({
    account: `bad-${crypto.randomUUID()}`, build: 1, storage: memoryStorage(), model: notes, retention, deadline
  }))
  return {
    tab: [
      tried(() => openTab({ account: 'bad', host, timeout: 100, deadline: 800, retention: 30 })),
      tried(() => openTab({ account: 'bad', host, timeout: 100, deadline: 800, retention: 1599 }))
    ],
    core: [core(30, 800), core(1599, 800)]
  }
}

/**
 * The tab stood still for longer than a command may be sent again, by one of
 * its clocks. When it moves again it gives the command up and posts nothing.
 */
export async function stoodStill(clock: 'wall' | 'steady') {
  const w = world()
  const jump = { wall: 0, steady: 0 }
  let drop = true
  let jumped = false
  let late = 0
  const tab = w.tab(w.start(), {
    timeout: 150, deadline: 2000,
    now: () => Date.now() + jump.wall,
    steady: () => performance.now() + jump.steady,
    drop: message => drop && message.type === 'result',
    tap: message => { if (jumped && (message.type === 'command' || message.type === 'inquire')) late++ }
  })
  await until(tab, 'active')
  const sent = tab.send<{ text: string }>(append('n', 'X'), 'k').then(result => result.text, failure)
  while (await w.text('n') !== 'X') await sleep(5)
  jumped = true
  jump[clock] = 3_600_000
  const result = { sent: await sent, late, stored: await w.text('n') }
  drop = false
  w.close()
  return result
}

/** The core's own tables are not the model's to read or write. */
export async function reservedTables() {
  const w = world()
  const address = w.start({
    model: {
      ...notes,
      reads: query => 'ops' in (query as object) ? [{ table: 'whit.ops' }] : notes.reads(query),
      read: (rows, query) => 'ops' in (query as object) ? rows.all('whit.ops').length : notes.read(rows, query),
      isQuery: () => true,
      writes: command => [
        ...notes.writes(command),
        ...('declare' in command ? [{ table: 'whit.ops', key: (command as { declare: string }).declare }] : [])
      ],
      apply(tx, command) {
        const poke = (command as { poke?: string }).poke
        if (poke) tx.delete('whit.ops', poke)
        return notes.apply(tx, command)
      }
    }
  })
  const [first, second] = [w.tab(address), w.tab(address)]
  await Promise.all([until(first, 'active'), until(second, 'active')])
  const once = (await first.send<{ text: string }>(append('n', 'X'), 'k')).text
  const ops = first.source<unknown>({ ops: true }, 'nothing')
  ops.subscribe(() => {})
  const declared = await first.send({ ...append('n', '!'), declare: 'k', poke: 'k' }).catch(failure)
  const undeclared = await first.send({ ...append('n', '?'), poke: 'k' }).catch(failure)
  const again = await second.send<{ text: string }>(append('n', 'X'), 'k').then(result => result.text, failure)
  await sleep(100)
  const result = { once, declared, undeclared, again, stored: await w.text('n'), ops: ops.getSnapshot() }
  w.close()
  return result
}

/** While a tab has no core, a command that is due to be sent again does not spin a timer. */
export async function idleTimers() {
  const w = world()
  let drop = false
  const tab = w.tab(w.start(), { timeout: 40, deadline: 450, drop: () => drop })
  await until(tab, 'active')
  drop = true
  const timer = globalThis.setTimeout
  let immediate = 0
  globalThis.setTimeout = ((handler: TimerHandler, ms?: number, ...rest: unknown[]) => {
    if (!ms) immediate++
    return timer(handler, ms, ...rest)
  }) as typeof setTimeout
  const sent = await tab.send(append('n', 'x'), 'k').catch(failure)
  globalThis.setTimeout = timer
  w.close()
  return { sent, few: immediate < 5 }
}

/** A rejection names the opId, so that a command the tab named itself can be sent again. */
export async function opIdOnError() {
  const w = world()
  let drop = true
  const tab = w.tab(w.start(), { timeout: 100, deadline: 300, drop: message => drop && message.type === 'result' })
  await until(tab, 'active')
  const error = await tab.send(append('n', 'x')).catch(error => error as CoreError)
  drop = false
  const opId = (error as CoreError).opId
  const again = typeof opId === 'string'
    ? await tab.send<{ text: string }>(append('n', 'x'), opId).then(result => result.text, failure)
    : 'no opId'
  const result = { applied: String((error as CoreError).applied), again, stored: await w.text('n') }
  w.close()
  return result
}
