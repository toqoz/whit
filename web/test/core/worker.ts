import { serve, startCore, type Storage } from '../../whit-core.js'
import { storageOn } from '../../whit-core-memory.js'
import { disk } from './disk.js'
import { notes, reads, type Command, type Query } from './notes.js'

// The page's address selects the build and the faults, so that two builds are two workers.
const params = new URL(location.href).searchParams
const build = Number(params.get('build') ?? 1)
const scope = globalThis as unknown as { close(): void }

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
      const result = await inner.write(generation, needs, tx => {
        const result = change(tx)
        if (dying === 'before') throw new Error('die')
        return result
      }).catch(error => dying === 'before' ? die() : Promise.reject(error))
      return dying === 'after' ? die() : result
    }
  }
}

serve(place => startCore({
  ...place,
  build,
  storage: faulty(storageOn(disk)),
  standby: params.get('standby') === 'read' ? 'read' : 'closed',
  holderTimeout: Number(params.get('holderTimeout') ?? 300),
  onEnvironment: next => { environment = next },
  model: {
    reads: (query: Query | { stats: number }) => 'stats' in query ? [] : notes.reads(query),
    // A new number reads the counters again.
    read: (rows, query) => 'stats' in query
      ? { reads: Object.fromEntries(reads), environment }
      : notes.read(rows, query),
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
}))
