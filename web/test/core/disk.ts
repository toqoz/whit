import type { Need } from '../../whit-core.js'
import type { Disk, Row } from '../../whit-core-memory.js'

/**
 * A small IndexedDB disk for these tests only. A core that is replaced here
 * must find what the last one wrote, and a worker's memory ends with it. In
 * WebKit a SharedWorker starts again when the tab that created it closes.
 * It also records every commit tried, for the tests to read.
 */
export interface Commit { generation: number; accepted: boolean; rows: Row[]; writer: string }

/** A worker names itself here, so that the record tells which one wrote. */
export const identity = { writer: '' }

const opened = new Promise<IDBDatabase>((resolve, reject) => {
  const request = indexedDB.open('whit-test-disk', 1)
  request.onupgradeneeded = () => {
    request.result.createObjectStore('meta')
    request.result.createObjectStore('rows')
    request.result.createObjectStore('commits', { autoIncrement: true })
  }
  request.onsuccess = () => resolve(request.result)
  request.onerror = () => reject(request.error)
})

/** Run `body` in one transaction. Resolve with its result once the transaction completes. */
async function transact<T>(mode: IDBTransactionMode, body: (tx: IDBTransaction, result: (value: T) => void) => void) {
  const tx = (await opened).transaction(['meta', 'rows', 'commits'], mode)
  return new Promise<T>((resolve, reject) => {
    let value: T
    tx.oncomplete = () => resolve(value)
    tx.onabort = () => reject(tx.error ?? new Error('aborted'))
    body(tx, result => { value = result })
  })
}

function named(name: string, message: string) {
  return Object.assign(new Error(message), { name })
}

export const disk: Disk & { commits(): Promise<Commit[]> } = {
  generation: () => transact<number>('readonly', (tx, result) => {
    const read = tx.objectStore('meta').get('state')
    read.onsuccess = () => result(read.result?.generation ?? 0)
  }),
  async open(build, observed, signal) {
    let refusal: Error | undefined
    return transact<number>('readwrite', (tx, result) => {
      const meta = tx.objectStore('meta')
      const read = meta.get('state')
      read.onsuccess = () => {
        const state = read.result ?? { build: 0, generation: 0 }
        if (signal.aborted) refusal = named('AbortError', 'the core lost the account')
        else if (state.generation !== observed) refusal = named('StaleGeneration', `no longer at ${observed}`)
        else if (build < state.build) refusal = named('OutdatedBuild', `a newer build than ${build} has written this data`)
        if (refusal) return tx.abort()
        meta.put({ build, generation: observed + 1 }, 'state')
        result(observed + 1)
      }
    }).catch(error => {
      throw refusal ?? error
    })
  },
  read(needs: Need[]) {
    return transact<Row[]>('readonly', (tx, result) => {
      const found = new Map<string, Row>()
      result([])
      for (const { table, key } of needs) {
        const range = key === undefined ? IDBKeyRange.bound([table], [table, []]) : IDBKeyRange.only([table, key])
        const cursor = tx.objectStore('rows').openCursor(range)
        cursor.onsuccess = () => {
          if (!cursor.result) return
          found.set(JSON.stringify(cursor.result.key), [table, (cursor.result.key as string[])[1]!, cursor.result.value])
          result([...found.values()])
          cursor.result.continue()
        }
      }
    })
  },
  async commit(generation, rows) {
    let stale = false
    const log = (accepted: boolean) => (tx: IDBTransaction) => {
      tx.objectStore('commits').add({ generation, accepted, rows, writer: identity.writer })
    }
    await transact<void>('readwrite', tx => {
      const read = tx.objectStore('meta').get('state')
      read.onsuccess = () => {
        if (read.result?.generation !== generation) {
          stale = true
          return tx.abort()
        }
        for (const row of rows) {
          if (row.length < 3) tx.objectStore('rows').delete([row[0], row[1]])
          else tx.objectStore('rows').put(row[2], [row[0], row[1]])
        }
        log(true)(tx)
      }
    }).catch(async error => {
      if (!stale) throw error
      await transact<void>('readwrite', log(false))
      throw named('StaleGeneration', `generation ${generation} may no longer write`)
    })
  },
  commits: () => transact<Commit[]>('readonly', (tx, result) => {
    const all = tx.objectStore('commits').getAll()
    all.onsuccess = () => result(all.result)
  })
}

/**
 * How far a test has moved the clock of the cores of this profile, in ms.
 * A worker that starts later reads it here.
 */
export const clockShift = {
  read: () => transact<number>('readonly', (tx, result) => {
    const read = tx.objectStore('meta').get('shift')
    read.onsuccess = () => result(read.result ?? 0)
  }),
  move: (by: number) => transact<void>('readwrite', tx => {
    const store = tx.objectStore('meta')
    const read = store.get('shift')
    read.onsuccess = () => { store.put((read.result ?? 0) + by, 'shift') }
  })
}
