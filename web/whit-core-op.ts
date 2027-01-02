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
 * `unknown` command only after a core looked for its result and found none,
 * or after the one core that ever had it said it did nothing.
 */
export type Op =
  /** No core was sent this command. */
  | { readonly state: 'unsent' }
  /**
   * `sends` cores may have it. A command whose opId the caller chose starts
   * here with `Infinity`: an earlier tab may have sent it.
   */
  | { readonly state: 'unknown'; readonly sends: number }
  | { readonly state: 'applied'; readonly value: unknown }
  | { readonly state: 'refused' }

export type OpEvent =
  /** The tab posted the command to a core. */
  | { readonly type: 'sent' }
  /** A core applied it, now or earlier, and this is the result. */
  | { readonly type: 'result'; readonly value: unknown }
  /** A core looked for a result, found none, wrote nothing and has no other copy waiting. */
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

/** A command that did not resolve: nothing was applied, or nobody can tell. */
export type Unapplied = Extract<Op, { state: 'refused' | 'unknown' }>

/** What a rejection tells the caller. `false` can come from `refused` alone. */
export const appliedOf = (op: Unapplied): false | undefined => op.state === 'refused' ? false : undefined
