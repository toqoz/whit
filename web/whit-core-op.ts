/**
 * What a tab knows about one command.
 *
 * ```
 * unsent ──sent──▶ unknown ──result──▶ applied
 *    │                │  ▲
 *    │ abandoned      │  └─ sent, abandoned, untouched after several sends
 *    ▼                ▼
 * refused ◀── absent, or untouched after a single send
 * ```
 *
 * Only `refused` means that nothing was applied. A tab can say so for an
 * `unknown` command only after a core said that it is refused for good, or
 * after the one core that ever had it said it did nothing.
 *
 * The core's part of the bargain: it calls a command absent only if no core
 * applied it, and never applies one that it called absent. The tab cannot
 * check that. The schedules in test/core/race.ts do.
 */
export type Op =
  /** No core was sent this command. */
  | { readonly state: 'unsent' }
  /**
   * `sends` cores may have it. A command that is sent again by its opId
   * starts here with `Infinity`: whoever had the opId may have sent it.
   */
  | { readonly state: 'unknown'; readonly sends: number }
  | { readonly state: 'applied'; readonly value: unknown }
  | { readonly state: 'refused' }

export type OpEvent =
  /** The tab posted the command to a core. */
  | { readonly type: 'sent' }
  /** A core applied it, now or earlier, and this is the result. */
  | { readonly type: 'result'; readonly value: unknown }
  /** A core says that the command was not applied and never will be. */
  | { readonly type: 'absent' }
  /** A core did nothing with this attempt and did not look for a result. */
  | { readonly type: 'untouched' }
  /** The tab stops trying. */
  | { readonly type: 'abandoned' }

export const fresh: Op = { state: 'unsent' }
/** The caller has the opId from an earlier try, so a tab may have sent the command. */
export const named: Op = { state: 'unknown', sends: Number.POSITIVE_INFINITY }

export function advance(op: Op, event: OpEvent): Op {
  switch (op.state) {
    case 'unsent':
      if (event.type === 'sent') return { state: 'unknown', sends: 1 }
      if (event.type === 'abandoned') return { state: 'refused' }
      // No core can answer for a command that none was sent.
      throw new Error(`a command that was not sent cannot be ${event.type}`)
    case 'unknown':
      switch (event.type) {
        case 'sent': return { state: 'unknown', sends: op.sends + 1 }
        case 'result': return { state: 'applied', value: event.value }
        case 'absent': return { state: 'refused' }
        // The one core that had it did nothing. With more sends, another may have.
        case 'untouched': return op.sends === 1 ? { state: 'refused' } : op
        case 'abandoned': return op
      }
    // The outcome is known and nothing changes it.
    case 'applied':
    case 'refused':
      return op
  }
}

/** A command whose promise ends without a result: nothing was applied, or nobody can tell. */
export type Unresolved = Extract<Op, { state: 'refused' | 'unknown' }>

/** What a rejection tells the caller. `false` can come from `refused` alone. */
export const appliedOf = (op: Unresolved): false | undefined => op.state === 'refused' ? false : undefined
