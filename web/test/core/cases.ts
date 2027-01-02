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
    ({ type: 'command', opId, attempt: 1, command: append('n', 'x'), ...more })
  for (const message of [
    null, 'hello', 7, {}, { type: 'hello' },
    { type: 'subscribe', id: 1, query: { list: '' } },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab: 5, visible: true, online: true },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: 'yes', online: true },
    { type: 'hello', protocol: PROTOCOL, account: w.account, tab, visible: true, online: true }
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
    type: 'hello', protocol: PROTOCOL, account: w.account, tab: holdTab(w.account), visible: true, online: true
  })
  await sleep(100)
  for (const opId of ['a', 'b', 'c']) {
    port1.postMessage({ type: 'command', opId, attempt: 1, command: append('n', opId) })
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

/** The core cannot post its reply. The tab's promise must still settle, and the command stay applied once. */
export async function replyCannotBePosted() {
  const w = world()
  let fail = true
  const tab = w.tab(w.start({ failPost: message => fail && message.type === 'result' && message.ok }), { timeout: 300 })
  await until(tab, 'active')
  const first = await Promise.race([
    tab.send<{ text: string }>(append('n', 'B'), 'post').then(result => result.text, failure),
    sleep(1500).then(() => 'still waiting')
  ])
  fail = false
  const again = await tab.send<{ text: string }>(append('n', 'B'), 'post').then(result => result.text, failure)
  const result = { first, again, stored: await w.text('n'), state: tab.status.getSnapshot().state }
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
 * the tab has sent the command again, and this time it is applied.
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
  const result = { sent, stored: await w.text('n') }
  w.close()
  return result
}
