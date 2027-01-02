import type { Model, Need } from '../../whit-core.js'

/** Notes with an outbox, as a model small enough to read in one look. */
export type Query = { list: string } | { pending: true }
export interface Note { id: string; text: string }
export type Command = {
  append: Note
  /** Test faults, read by the worker. They apply only in the core of generation `only`. */
  only?: number
  die?: 'before' | 'after'
  hang?: number
  refuse?: boolean
  /**
   * Try to drop a record of the core: naming its table, or just reaching for
   * it, or reaching and hiding the error. The worker's model and the schedules act on it.
   */
  poke?: 'openly' | 'undeclared' | 'quietly'
}

const NOTES = 'notes'
const OUTBOX = 'outbox'

/** How often each query was read, by its JSON text. */
export const reads = new Map<string, number>()

export const notes: Model<Query, unknown, Command, { text: string }> = {
  reads: (query): Need[] => [{ table: 'list' in query ? NOTES : OUTBOX }],
  read(rows, query) {
    const key = JSON.stringify(query)
    reads.set(key, (reads.get(key) ?? 0) + 1)
    if ('pending' in query) return rows.all(OUTBOX).length
    return rows.all(NOTES)
      .map(([id, text]) => ({ id, text: text as string }))
      .filter(note => note.text.includes(query.list))
  },
  // Any JSON value can arrive here, null included.
  isQuery(value) {
    const query = value as { list?: unknown; pending?: unknown } | null
    return typeof query?.list === 'string' || query?.pending === true
  },
  isCommand(value) {
    const append = (value as { append?: { id?: unknown; text?: unknown } | null } | null)?.append
    return typeof append?.id === 'string' && typeof append.text === 'string'
  },
  writes: ({ append }): Need[] => [{ table: NOTES, key: append.id }, { table: OUTBOX, key: append.id }],
  apply(tx, { append, refuse }) {
    if (refuse) throw new Error('refused')
    // Appending twice shows. Setting twice would not.
    const text = (tx.get(NOTES, append.id) as string | undefined ?? '') + append.text
    tx.put(NOTES, append.id, text)
    tx.put(OUTBOX, append.id, true)
    return { text }
  }
}
