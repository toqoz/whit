import {
  openTab, sharedWorkerHost, workerHost, type CoreError, type CoreHost, type CoreStatus
} from '../../whit-core-tab.js'
import type { Source } from '../../whit-web.js'
import { clockShift, disk } from './disk.js'
import type { Command, Note } from './notes.js'

// ?build=2 is a newer release. ?host=dedicated is a browser without SharedWorker.
// ?standby=read lets a second dedicated tab read. ?timeout= is in ms.
const params = new URL(location.href).searchParams
// ?pending=4 makes a tab remember few results. ?deadline= is in ms.
const limits = params.has('pending') ? { pending: Number(params.get('pending')) } : {}
const worker = `/test/core/worker.ts?${new URLSearchParams({
  build: params.get('build') ?? '1', standby: params.get('standby') ?? 'closed',
  ...(params.has('pending') ? { pending: params.get('pending')! } : {}),
  ...(params.has('retention') ? { retention: params.get('retention')! } : {})
})}`
// ?retention= is how long the core keeps a record, in ms. A test moves the clocks past it.
const retention = params.has('retention') ? Number(params.get('retention')) : undefined
let shift = await clockShift.read()
const faultChannel = new BroadcastChannel('whit-test-faults')
faultChannel.onmessage = ({ data }) => { if (data.forget && retention) shift += retention + 1 }
const account = params.get('account') ?? 'test'

const shared = params.get('host') !== 'dedicated' && typeof SharedWorker !== 'undefined'
const faults = { dropResults: false, dropNext: 0, slowNext: 0, settledDelay: 0 }
/** This tab's dedicated worker, if it has one. */
let own: Worker | undefined
/** Lose the core's replies to commands on their way to the tab, when a test says so. */
function lossy(host: CoreHost): CoreHost {
  return {
    open(to) {
      const link = host.open(to)
      const relay = new MessageChannel()
      link.port.onmessage = ({ data }) => {
        if (data?.type === 'result' && (faults.dropResults || faults.dropNext)) {
          if (faults.dropNext) faults.dropNext--
          return
        }
        // Later than the tab waits before it sends the command again.
        if (data?.type === 'result' && faults.slowNext) {
          faults.slowNext--
          return void setTimeout(() => relay.port1.postMessage(data), 1000)
        }
        relay.port1.postMessage(data)
      }
      relay.port1.onmessage = ({ data }) => {
        if (data?.type === 'settled' && faults.settledDelay) {
          setTimeout(() => link.port.postMessage(data), Math.random() * faults.settledDelay)
        } else link.port.postMessage(data)
      }
      return { ...link, port: relay.port2 }
    }
  }
}
const tab = openTab({
  account,
  timeout: Number(params.get('timeout') ?? 10_000),
  ...(params.has('deadline') ? { deadline: Number(params.get('deadline')) } : {}),
  ...(retention ? { retention } : {}),
  now: () => Date.now() + shift,
  limits,
  host: lossy(shared
    ? sharedWorkerHost(account, name => new SharedWorker(worker, { name, type: 'module' }))
    : workerHost(account, name => own = new Worker(worker, { name, type: 'module' })))
})

/** Keep one subscribed source per query, and count how often each published. */
const held = new Map<string, { source: Source<unknown>; published: number }>()
function hold<T>(query: unknown, initial: T) {
  const key = JSON.stringify(query)
  let entry = held.get(key)
  if (!entry) {
    const created = { source: tab.source<unknown>(query, initial), published: 0 }
    held.set(key, entry = created)
    created.source.subscribe(() => { created.published++ })
  }
  return entry as { source: Source<T>; published: number }
}

const element = (id: string) => document.getElementById(id)!
function show<T>(source: Source<T>, render: (value: T) => void) {
  source.subscribe(() => render(source.getSnapshot()))
  render(source.getSnapshot())
}
show(tab.status, status => {
  const text: Record<CoreStatus['state'], string> = {
    connecting: 'Connecting…',
    active: `Ready, generation ${status.generation}, ${shared ? 'shared' : 'dedicated'} worker`,
    elsewhere: `Open in another tab${status.readOnly ? ', shown here read-only' : ''}`,
    outdated: 'A newer version is open. Reload this tab.',
    failed: 'The storage could not be opened.',
    closed: 'Closed'
  }
  element('status').textContent = text[status.state]
})
show(hold<number>({ pending: true }, 0).source, count => {
  element('pending').textContent = `${count} waiting to send`
})
show(hold<Note[] | undefined>({ list: '' }, undefined).source, notes => {
  element('notes').replaceChildren(...(notes ?? []).map(note => {
    const item = document.createElement('li')
    item.textContent = `${note.id}: ${note.text}`
    return item
  }))
})

const form = element('append') as HTMLFormElement
/** A save whose outcome nobody knows yet. Append asks about this one again, with its opId, before anything new. */
let unsettled: { opId: string; id: string; text: string } | undefined
form.addEventListener('submit', async event => {
  event.preventDefault()
  const data = new FormData(form)
  const { id, text } = unsettled ?? { id: String(data.get('id')), text: String(data.get('text')) }
  const fields = [form.elements.namedItem('id'), form.elements.namedItem('text')] as HTMLInputElement[]
  const lock = (locked: boolean) => { for (const field of fields) field.readOnly = locked }
  const saved = () => {
    unsettled = undefined
    lock(false)
    form.text.value = ''
    element('failure').textContent = ''
  }
  try {
    await tab.send({ append: { id, text } }, unsettled?.opId)
    saved()
  } catch (error) {
    const { applied, opId, message } = error as CoreError
    // Applied earlier. Only its result went elsewhere.
    if (applied === true) return saved()
    if (applied === undefined) {
      // The text stays, and the same command is sent next time. A new one could save it twice.
      unsettled = { opId, id, text }
      lock(true)
      element('failure').textContent = 'It is not known whether this was saved. Press Append to ask again.'
    } else {
      unsettled = undefined
      lock(false)
      element('failure').textContent = `Not saved: ${message}`
    }
  }
})

// ?early=id:text appends before any core has answered.
const early = params.get('early')?.split(':')
const sentEarly = early && tab.send<{ text: string }>({ append: { id: early[0], text: early[1] } })
  .then(result => result.text, error => `${error.reason}: applied=${error.applied}`)

const claims: unknown[] = []
const peers = new BroadcastChannel(`whit:${account}`)
peers.onmessage = ({ data }) => { if (data.type === 'held') claims.push(data) }

let visibility: DocumentVisibilityState | undefined
let stats = 0
const app = {
  status: () => tab.status.getSnapshot(),
  list: (filter = '') => hold<Note[] | undefined>({ list: filter }, undefined).source.getSnapshot(),
  published: (filter = '') => hold({ list: filter }, undefined).published,
  pending: () => hold<number>({ pending: true }, 0).source.getSnapshot(),
  early: () => sentEarly,
  /** Arm faults in every core worker: `{ writes: 1 }`, `{ posts: 1 }` or `{ die: true }`. `{ clear: true }` disarms. */
  fault(fault: { writes?: number; posts?: number; die?: boolean; clear?: boolean; forget?: boolean }) {
    // A channel does not deliver to the page that posts. Tabs and workers that start later read the new time.
    if (fault.forget && retention) {
      shift += retention + 1
      void clockShift.write(shift).then(() => faultChannel.postMessage(fault))
    } else faultChannel.postMessage(fault)
  },
  /** End this tab's own dedicated worker, and no other. */
  terminate: () => own?.terminate(),
  /** Claims of the account heard so far, and a way to make one arrive again. */
  claims: () => claims.length,
  replay: (index: number) => peers.postMessage(claims[index % claims.length]),
  /** A note's text as stored, without asking a core. */
  stored: async (id: string) => (await disk.read([{ table: 'notes', key: id }]))[0]?.[2] as string | undefined,
  faults,
  /** Like append, but tells how a refusal answered `applied`. */
  send: (id: string, text: string, opId?: string, fault: Partial<Command> = {}) =>
    tab.send<{ text: string }>({ ...fault, append: { id, text } }, opId)
      .then(result => result.text, error => `${error.reason}: applied=${error.applied}`),
  /** Resolve to the text after the append, or to the reason it was refused. */
  append: (id: string, text: string, fault: Partial<Command> = {}, opId?: string) =>
    tab.send<{ text: string }>({ ...fault, append: { id, text } }, opId)
      .then(result => result.text, error => `${error.reason}: ${error.message}`),
  /** Read the worker's counters once. */
  stats: () => new Promise(resolve => {
    const source = tab.source<unknown>({ stats: ++stats }, undefined)
    const stop = source.subscribe(() => { stop(); resolve(source.getSnapshot()) })
  }),
  commits: () => disk.commits(),
  /** Headless pages are always visible, so a test says otherwise. */
  setVisible(visible: boolean) {
    if (!visibility) Object.defineProperty(document, 'visibilityState', { get: () => visibility })
    visibility = visible ? 'visible' : 'hidden'
    document.dispatchEvent(new Event('visibilitychange'))
  },
  close: () => tab.close()
}
Object.assign(globalThis, { app })
export type App = typeof app
