import { serve, startCore, type Place, type Storage } from '../../whit-core.js'
import { storageOn } from '../../whit-core-memory.js'
import { disk, identity } from './disk.js'
import { notes, reads, type Command, type Query } from './notes.js'

// The page's address selects the build and the faults, so that two builds are two workers.
const params = new URL(location.href).searchParams
const build = Number(params.get('build') ?? 1)
const scope = globalThis as unknown as { close(): void }

identity.writer = crypto.randomUUID()
const RETENTION = 60_000
let shift = 0

// A page arms faults for every core worker of the profile. Each takes effect once.
const armed = { writes: 0, posts: 0 }
new BroadcastChannel('whit-test-faults').onmessage = ({ data }) => {
  if (data.die) return scope.close()
  if (data.clear) armed.writes = armed.posts = 0
  // Move this core's clock past the time it keeps a record.
  if (data.forget) shift += RETENTION + 1
  armed.writes += data.writes ?? 0
  armed.posts += data.posts ?? 0
}

/** Fail the core's own post of a reply, as for a value that cannot be copied. */
function unreliable(port: MessagePort): MessagePort {
  return Object.create(port, {
    postMessage: {
      value(message: { type: string; ok?: boolean }) {
        if (message.type === 'result' && message.ok && armed.posts) {
          armed.posts--
          throw new DOMException('could not be cloned', 'DataCloneError')
        }
        port.postMessage(message)
      }
    },
    onmessage: { set(handler) { port.onmessage = handler } },
    close: { value: () => port.close() }
  })
}

/** The generation this worker's core opened. A fault names the one it is for. */
let current = 0
let dying: Command['die']
let environment = { foreground: false, online: true }
const die = () => {
  scope.close()
  // close() lets the current task finish. Nothing after this may run.
  return new Promise<never>(() => {})
}

/** End the worker around a commit, as a crash would. */
function faulty(inner: Storage): Storage {
  return {
    generation: inner.generation,
    open: async (...args) => current = await inner.open(...args),
    read: inner.read,
    async write(generation, needs, change) {
      if (armed.writes) {
        armed.writes--
        throw new Error('disk full')
      }
      const result = await inner.write(generation, needs, tx => {
        const result = change(tx)
        if (dying === 'before') throw new Error('die')
        return result
      }).catch(error => dying === 'before' ? die() : Promise.reject(error))
      return dying === 'after' ? die() : result
    }
  }
}

const start = (place: Place) => startCore({
  ...place,
  build,
  storage: faulty(storageOn(disk)),
  standby: params.get('standby') === 'read' ? 'read' : 'closed',
  holderTimeout: Number(params.get('holderTimeout') ?? 300),
  retention: RETENTION,
  now: () => Date.now() + shift,
  limits: params.has('pending') ? { pending: Number(params.get('pending')) } : {},
  onEnvironment: next => { environment = next },
  model: {
    reads: (query: Query | { stats: number }) => 'stats' in query ? [] : notes.reads(query),
    // A new number reads the counters again.
    read: (rows, query) => 'stats' in query
      ? { reads: Object.fromEntries(reads), environment }
      : notes.read(rows, query),
    isQuery: value => (typeof value === 'object' && value !== null && 'stats' in value) || notes.isQuery!(value),
    isCommand: notes.isCommand,
    writes: notes.writes,
    apply(tx, command: Command) {
      // The core that replaces this one gets the same command and must not fail the same way.
      const mine = command.only === current
      dying = mine ? command.die : undefined
      // Hold the thread between the read and the commit. No message is answered meanwhile.
      if (mine && command.hang) for (const end = performance.now() + command.hang; performance.now() < end;);
      return notes.apply(tx, command)
    }
  }
})
serve(place => {
  const core = start(place)
  return { connect: port => core.connect(unreliable(port)) }
})
