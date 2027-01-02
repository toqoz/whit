/** What a tab and a core say to each other, and the names both derive from an account. */

/** Raise when either side could misread the other. A core refuses any other value. */
export const PROTOCOL = 1

export type TabMessage =
  /** First on every port. The tab already holds its lock. */
  | { type: 'hello'; protocol: number; account: string; tab: string; visible: boolean; online: boolean }
  | { type: 'subscribe'; id: number; query: unknown }
  | { type: 'unsubscribe'; id: number }
  /** `settled` names earlier commands whose replies arrived, so the core can drop their records. */
  | { type: 'command'; opId: string; command: unknown; settled: string[] }
  | { type: 'visible'; visible: boolean }
  | { type: 'online'; online: boolean }
  | { type: 'ping'; id: number }

export type CoreMessage =
  /** This core holds the account and has advanced the generation. Earlier subscriptions on the port are void. */
  | { type: 'welcome'; instance: string; generation: number }
  /**
   * Another core holds the account. `address` names it when tabs can connect
   * to it. `silent` means it did not answer. Earlier subscriptions are void.
   */
  | { type: 'standby'; instance: string; address?: string; silent: boolean; readable: boolean }
  /** This core has stopped for good. Only `superseded` is worth connecting again. */
  | { type: 'retired'; reason: Retired }
  /** `generation` is 0 from a core on standby. `sequence` rises within one core. */
  | { type: 'snapshot'; id: number; generation: number; sequence: number; value: unknown }
  /** Sent after the write is durable. */
  | { type: 'result'; opId: string; ok: true; value: unknown }
  /**
   * `applied` is false only when the core looked for an earlier result of this
   * `opId`, found none and wrote nothing. It is null when the core could not look.
   */
  | { type: 'result'; opId: string; ok: false; error: string; applied: false | null }
  | { type: 'pong'; id: number }

/**
 * `outdated`: a newer build owns the account, or the protocols differ. Reload the tab.
 * `superseded`: another core took the account from this one.
 * `failed`: the storage could not be opened.
 */
export type Retired = 'outdated' | 'superseded' | 'failed'

/** Cores of one account talk on this BroadcastChannel. */
export type PeerMessage =
  /**
   * A core wants the account, or asks whether its holder still answers. A
   * core with a lower build retires, whether it holds the account or waits.
   */
  | { type: 'arrive'; instance: string; build: number }
  /** The sender holds the account lock. */
  | { type: 'held'; instance: string; build: number; address?: string }
  /** The holder committed a write to these tables. */
  | { type: 'changed'; instance: string; tables: string[] }

export const channelName = (account: string) => `whit:${account}`
/** Held by the one core that may write, for as long as it lives. */
export const coreLock = (account: string) => `whit:${account}:core`
/** Held by every core, writing or not. It frees when that core ends. */
export const instanceLock = (account: string, instance: string) => `whit:${account}:core:${instance}`
/** Held by a tab. It frees when the tab closes, which no port reports. */
export const tabLock = (account: string, tab: string) => `whit:${account}:tab:${tab}`

/** The name of the worker that runs a core. A replacement that steals the lock needs a name of its own. */
export function workerName(account: string, steal?: string) {
  const name = `whit:${encodeURIComponent(account)}`
  return steal === undefined ? name : `${name}#steal:${steal}`
}

export function parseWorkerName(name: string) {
  const match = /^whit:([^#]*)(#steal:.*)?$/.exec(name)
  if (!match) throw new Error(`not a Whit core worker name: ${JSON.stringify(name)}`)
  return { account: decodeURIComponent(match[1]!), steal: match[2] !== undefined }
}

/** What one tab may ask of a core. Both sides apply the same numbers. */
export interface Limits {
  /** The length of a query or a command as JSON text. */
  json: number
  /** Subscriptions of one tab. */
  subscriptions: number
  /** Commands of one tab without a reply. */
  pending: number
  /** Settled commands named in one message. */
  settled: number
}

export const LIMITS: Limits = { json: 1 << 20, subscriptions: 1024, pending: 1024, settled: 256 }

/** The length of a value as JSON text, or undefined if it is not JSON. */
export function jsonLength(value: unknown) {
  try {
    return JSON.stringify(value)?.length
  } catch {
    return undefined
  }
}

/** A time for setTimeout: finite, above zero and within its 32 bits. */
export function duration(name: string, ms: number) {
  if (!(ms > 0 && ms <= 0x7fffffff)) throw new RangeError(`${name} must be a positive number of milliseconds, not ${ms}`)
  return ms
}

type Fields = Record<string, unknown>
const fields = (value: unknown): value is Fields => typeof value === 'object' && value !== null
const text = (value: unknown, most = 128) => typeof value === 'string' && value.length > 0 && value.length <= most
const count = (value: unknown) => Number.isSafeInteger(value) && (value as number) >= 0
const flag = (value: unknown) => typeof value === 'boolean'

/** A message from a tab if it is one, within the limits. The query and command are not looked into. */
export function readTabMessage(data: unknown, limits: Limits): TabMessage | undefined {
  if (!fields(data)) return
  const ok = (() => {
    switch (data.type) {
      case 'hello':
        // Another protocol may shape the rest differently. The core refuses it by its number.
        if (typeof data.protocol === 'number' && data.protocol !== PROTOCOL) return true
        return data.protocol === PROTOCOL && text(data.account, 1024) && text(data.tab) &&
          flag(data.visible) && flag(data.online)
      case 'subscribe': return count(data.id) && 'query' in data
      case 'unsubscribe': return count(data.id)
      case 'command':
        return text(data.opId) && 'command' in data && Array.isArray(data.settled) &&
          data.settled.length <= limits.settled && data.settled.every(opId => text(opId))
      case 'visible': return flag(data.visible)
      case 'online': return flag(data.online)
      case 'ping': return count(data.id)
      default: return false
    }
  })()
  return ok ? data as TabMessage : undefined
}

export function readCoreMessage(data: unknown): CoreMessage | undefined {
  if (!fields(data)) return
  const ok = (() => {
    switch (data.type) {
      case 'welcome': return text(data.instance) && count(data.generation)
      case 'standby':
        return text(data.instance) && flag(data.silent) && flag(data.readable) &&
          (data.address === undefined || text(data.address, 2048))
      case 'retired': return data.reason === 'outdated' || data.reason === 'superseded' || data.reason === 'failed'
      case 'snapshot': return count(data.id) && count(data.generation) && count(data.sequence)
      case 'result':
        return text(data.opId) && (data.ok === true ||
          (data.ok === false && typeof data.error === 'string' && (data.applied === false || data.applied === null)))
      case 'pong': return count(data.id)
      default: return false
    }
  })()
  return ok ? data as CoreMessage : undefined
}

export function readPeerMessage(data: unknown): PeerMessage | undefined {
  if (!fields(data) || !text(data.instance)) return
  const ok = (() => {
    switch (data.type) {
      case 'arrive': return count(data.build)
      case 'held': return count(data.build) && (data.address === undefined || text(data.address, 2048))
      case 'changed': return Array.isArray(data.tables) && data.tables.every(table => typeof table === 'string')
      default: return false
    }
  })()
  return ok ? data as PeerMessage : undefined
}
