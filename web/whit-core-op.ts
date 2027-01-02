/**
 * What a tab knows about one command, by its opId.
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
 * `unknown` command only after a core recorded that it refused it, or after
 * the one core that ever had it said it did nothing.
 *
 * The core's part of the bargain: for as long as it keeps records, it calls
 * a command absent only if no core applied it, and it never applies one that
 * it called absent. The tab cannot check that. The schedules in
 * test/core/race.ts do.
 */
export type Op =
  /** No core was sent this command. */
  | { readonly state: 'unsent' }
  /**
   * `sends` cores may have it. A command whose opId the caller chose starts
   * here with `Infinity`: an earlier tab may have sent it.
   */
  | { readonly state: 'unknown'; readonly sends: number }
  /** Without a result when a tab fetched it earlier and the core let it go. */
  | { readonly state: 'applied'; readonly result?: { readonly value: unknown } }
  | { readonly state: 'refused' }

export type OpEvent =
  /** The tab posted the command to a core. */
  | { readonly type: 'sent' }
  /** A core applied it, now or earlier, and this is the result. */
  | { readonly type: 'result'; readonly value: unknown }
  /** A core applied it earlier and no longer has the result. */
  | { readonly type: 'spent' }
  /** A core recorded that the command is refused. No core applies it after that. */
  | { readonly type: 'absent' }
  /** A core did nothing with this attempt and did not look for a result. */
  | { readonly type: 'untouched' }
  /** The tab stops trying. */
  | { readonly type: 'abandoned' }

export const fresh: Op = { state: 'unsent' }
/** The caller names the opId, so an earlier tab may have sent it. */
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
        case 'result': return { state: 'applied', result: { value: event.value } }
        case 'spent': return { state: 'applied' }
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

/** A command whose promise ends without a result. */
export type Unresolved = Exclude<Op, { state: 'unsent' }>

/**
 * What a rejection tells the caller: true when the command was applied,
 * false when it was not and will not be, undefined when nobody can tell.
 * `false` can come from `refused` alone.
 */
export function appliedOf(op: Unresolved): boolean | undefined {
  return op.state === 'applied' ? true : op.state === 'refused' ? false : undefined
}
