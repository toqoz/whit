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
  /** Sent after the write is durable. A failure means nothing was applied. */
  | { type: 'result'; opId: string; ok: true; value: unknown }
  | { type: 'result'; opId: string; ok: false; error: string }
  | { type: 'pong'; id: number }

/**
 * `outdated`: a newer build owns the account, or the protocols differ. Reload the tab.
 * `superseded`: another core took the account from this one.
 * `failed`: the storage could not be opened.
 */
export type Retired = 'outdated' | 'superseded' | 'failed'

/** Cores of one account talk on this BroadcastChannel. */
export type PeerMessage =
  /** A core has started and wants the account. A holder with a lower build retires. */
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
