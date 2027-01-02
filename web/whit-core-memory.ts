import type { Need, Rows, Storage, Tx } from './whit-core.js'

/** A stored row, or with no value a row to delete. */
export type Row = [table: string, key: string, value?: unknown]

/**
 * A store that cannot run a callback inside its transaction. `commit` checks
 * the generation and stores every row, or stores none and rejects.
 */
export interface Disk {
  generation(): Promise<number>
  /**
   * Advance the generation and return it, unless it is no longer `observed`
   * (`StaleGeneration`), `signal` has aborted (`AbortError`) or a higher
   * build has written the rows (`OutdatedBuild`).
   */
  open(build: number, observed: number, signal: AbortSignal): Promise<number>
  read(needs: Need[]): Promise<Row[]>
  commit(generation: number, rows: Row[]): Promise<void>
}

function named(name: string, message: string) {
  return Object.assign(new Error(message), { name })
}

/** Rows kept in this realm. They end with it. */
export function memoryDisk(): Disk {
  const tables = new Map<string, Map<string, unknown>>()
  let generation = 0
  let stored = 0
  return {
    generation: async () => generation,
    async open(build, observed, signal) {
      if (signal.aborted) throw named('AbortError', 'the core lost the account while it opened the storage')
      if (observed !== generation) {
        throw named('StaleGeneration', `the generation is ${generation}, no longer ${observed}`)
      }
      if (build < stored) throw named('OutdatedBuild', `build ${stored} has written this data; build ${build} may not`)
      stored = build
      return ++generation
    },
    async read(needs) {
      const rows = new Map<string, Row>()
      for (const { table, key } of needs) {
        for (const [k, value] of tables.get(table) ?? []) {
          if (key === undefined || key === k) rows.set(JSON.stringify([table, k]), [table, k, structuredClone(value)])
        }
      }
      return [...rows.values()]
    },
    async commit(expected, rows) {
      if (expected !== generation) {
        throw named('StaleGeneration', `generation ${expected} may no longer write; the data is at ${generation}`)
      }
      // Copy every row before any is stored. A value that cannot be copied
      // then fails the commit with nothing written, as a transaction would.
      const copies = rows.map((row): Row => row.length < 3 ? row : [row[0], row[1], structuredClone(row[2])])
      for (const row of copies) {
        const [table, key] = row
        let kept = tables.get(table)
        if (!kept) tables.set(table, kept = new Map())
        if (row.length < 3) kept.delete(key)
        else kept.set(key, row[2])
      }
    }
  }
}

/**
 * A storage over a disk: read the declared rows, run the callback on them,
 * then commit its writes. Nothing else can write in between, because the
 * commit fails for any core but the one of the latest generation and a core
 * runs one transaction at a time.
 */
export function storageOn(disk: Disk): Storage {
  function rows(needs: Need[], read: Row[]) {
    const tables = new Map<string, Map<string, unknown>>()
    for (const [table, key, value] of read) table_(table).set(key, value)
    function table_(table: string) {
      let found = tables.get(table)
      if (!found) tables.set(table, found = new Map())
      return found
    }
    function declared(table: string, key?: string) {
      const ok = needs.some(need => need.table === table && (need.key === undefined || need.key === key))
      if (!ok) throw new Error(`the transaction did not declare ${key === undefined ? `all of ${table}` : `${table}/${key}`}`)
    }
    const written: Row[] = []
    /** Rows this transaction put. Readers get copies, so that nothing changes what waits to be committed. */
    const put = new Set<unknown>()
    const out = (value: unknown) => put.has(value) ? structuredClone(value) : value
    const tx: Tx = {
      get(table, key) {
        declared(table, key)
        return out(tables.get(table)?.get(key))
      },
      all(table) {
        declared(table)
        return [...table_(table)].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)
          .map(([key, value]): [string, unknown] => [key, out(value)])
      },
      put(table, key, value) {
        declared(table, key)
        const copy = structuredClone(value)
        if (typeof copy === 'object' && copy !== null) put.add(copy)
        table_(table).set(key, copy)
        written.push([table, key, copy])
      },
      delete(table, key) {
        declared(table, key)
        table_(table).delete(key)
        written.push([table, key])
      }
    }
    return { tx, written }
  }

  return {
    generation: () => disk.generation(),
    open: (build, observed, signal) => disk.open(build, observed, signal),
    async read<T>(needs: Need[], view: (rows: Rows) => T) {
      return view(rows(needs, await disk.read(needs)).tx)
    },
    async write<T>(generation: number, needs: Need[], change: (tx: Tx) => T) {
      const { tx, written } = rows(needs, await disk.read(needs))
      // A throw here leaves the disk as it was.
      const result = change(tx)
      await disk.commit(generation, written)
      return result
    }
  }
}

/** The storage for tests and for a core that needs to keep nothing. */
export const memoryStorage = () => storageOn(memoryDisk())
