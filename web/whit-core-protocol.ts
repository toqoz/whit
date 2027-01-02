/** What a tab and a core say to each other, and the names both derive from an account. */

/** Raise when either side could misread the other. A core refuses any other value. */
export const PROTOCOL = 1

export type TabMessage =
  /** First on every port. The tab already holds its lock. */
  | { type: 'hello'; protocol: number; account: string; tab: string; visible: boolean; online: boolean }
  | { type: 'subscribe'; id: number; query: unknown }
  | { type: 'unsubscribe'; id: number }
  /** Ask for a sender's number. The core answers with `sender`. */
  | { type: 'register' }
  /**
   * The command `seq` of a sender. A sender counts its commands from 1, and
   * the pair names the command for good: the same pair is the same command,
   * whichever tab posts it and however often. `settled`, from the sender
   * itself, says that it needs no answer any more about commands up to that one.
   */
  | { type: 'command'; sender: number; seq: number; settled?: number; command: unknown }
  /** Ask what became of a command, without applying it. The core answers only if it is decided. */
  | { type: 'inquire'; sender: number; seq: number }
  /** The sender needs no answer any more about its commands up to `seq`. */
  | { type: 'settled'; sender: number; seq: number }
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
  /** A number no sender had before and none will have again. */
  | { type: 'sender'; sender: number }
  /** Sent after the write is durable. */
  | { type: 'result'; sender: number; seq: number; ok: true; value: unknown }
  /**
   * What the core knows of the command when it does not send a result:
   * - false: it was not applied and never will be.
   * - `untouched`: this attempt did nothing, and the core did not look.
   * - null: the core cannot say.
   * With `gone` the core has no record of the sender any more. None of its
   * commands will be applied, and the tab needs a new number.
   */
  | {
      type: 'result'; sender: number; seq: number; ok: false; error: string
      applied: false | 'untouched' | null; gone?: boolean
    }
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
  | { type: 'arrive'; instance: string; build: number; probe: number }
  /**
   * The sender holds the account lock. With `to` and `probe` it answers that
   * question of that core, which proves it alive now. Without them it only
   * announces that it took the lock.
   */
  | { type: 'held'; instance: string; build: number; address?: string; to?: string; probe?: number }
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
  /** The size of a query or a command, in bytes of UTF-8 JSON text. */
  json: number
  /** The size of a snapshot or a command's result, in bytes of UTF-8 JSON text. */
  value: number
  /** Subscriptions of one tab. */
  subscriptions: number
  /** Commands of one tab without a reply. Also the commands with an unknown outcome that a tab keeps track of. */
  pending: number
}

export const LIMITS: Limits = { json: 1 << 20, value: 1 << 24, subscriptions: 1024, pending: 1024 }

/** The characters of an error's text that cross a port. */
export const ERROR_LENGTH = 1024

/** The limits with the given ones in place. Each is a whole number above zero. */
export function limitsWith(given: Partial<Limits> = {}): Limits {
  const limits = { ...LIMITS, ...given }
  for (const name of Object.keys(LIMITS) as (keyof Limits)[]) {
    if (!Number.isSafeInteger(limits[name]) || limits[name] < 1) {
      throw new RangeError(`limits.${name} must be a whole number above zero, not ${String(limits[name])}`)
    }
  }
  return limits
}

/** The bytes of a string as UTF-8. */
function utf8(text: string) {
  let bytes = text.length
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i)
    if (unit < 0x80) continue
    // Two units of a pair are four bytes together. JSON text has no lone ones: it escapes them.
    bytes += unit < 0x800 || (unit >= 0xd800 && unit <= 0xdfff) ? 1 : 2
  }
  return bytes
}

/**
 * The size of a value as JSON text in UTF-8 bytes, if it is a JSON value no
 * larger than `most`: null, a boolean, a finite number, a string, or arrays
 * and plain objects of those, nested at most 64 deep. JSON.stringify would instead turn
 * NaN into null and drop what it does not know.
 */
export function jsonSize(value: unknown, most: number, depth = 0): number | undefined {
  let size: number | undefined
  if (value === null) size = 4
  else if (typeof value === 'boolean') size = value ? 4 : 5
  else if (typeof value === 'number') size = Number.isFinite(value) ? String(value).length : undefined
  else if (typeof value === 'string') size = value.length > most ? undefined : utf8(JSON.stringify(value))
  else if (typeof value !== 'object' || depth >= 64) size = undefined
  else if (Array.isArray(value)) {
    size = 2 + Math.max(0, value.length - 1)
    // A hole reads as undefined, which is not JSON.
    for (let i = 0; i < value.length && size !== undefined && size <= most; i++) {
      const item = jsonSize(value[i], most - size, depth + 1)
      size = item === undefined ? undefined : size + item
    }
  } else {
    const prototype = Object.getPrototypeOf(value)
    if (prototype !== Object.prototype && prototype !== null) return undefined
    const keys = Object.keys(value)
    size = 2 + Math.max(0, keys.length - 1)
    for (let i = 0; i < keys.length && size !== undefined && size <= most; i++) {
      const item = jsonSize((value as Record<string, unknown>)[keys[i]!], most - size, depth + 1)
      size = item === undefined ? undefined : size + utf8(JSON.stringify(keys[i])) + 1 + item
    }
  }
  return size !== undefined && size <= most ? size : undefined
}

/** Tables whose names start so are the core's. A model may not name them. */
export const RESERVED = 'whit.'

/** The name of a command for callers: its sender and its number there. */
export const opIdOf = (sender: number, seq: number) => `${sender}.${seq}`

export function parseOpId(opId: unknown) {
  const match = typeof opId === 'string' ? /^([1-9]\d{0,15})\.([1-9]\d{0,15})$/.exec(opId) : null
  return match ? { sender: Number(match[1]), seq: Number(match[2]) } : undefined
}

/** A time in whole milliseconds, above zero and within the 32 bits of setTimeout. */
export function duration(name: string, ms: unknown) {
  if (!Number.isSafeInteger(ms) || (ms as number) <= 0 || (ms as number) > 0x7fffffff) {
    throw new RangeError(`${name} must be a whole number of milliseconds above zero, not ${String(ms)}`)
  }
  return ms as number
}

// The one description of every message. A receiver passes what arrives
// through `readTabMessage`, `readCoreMessage` or `readPeerMessage` and acts
// only on what comes back. Whit Build is to generate this from the Rust
// declarations, with the app's own query and command types in place of JSON.

type Check = (value: unknown, limits: Limits) => boolean
/** The fields a message needs. A message may be one of several shapes. */
type Shape = Record<string, Check>

const text = (most = 128): Check => value => typeof value === 'string' && value.length > 0 && value.length <= most
const count: Check = value => Number.isSafeInteger(value) && (value as number) >= 0
const number: Check = value => Number.isSafeInteger(value) && (value as number) >= 1
const flag: Check = value => typeof value === 'boolean'
const is = (...allowed: unknown[]): Check => value => allowed.includes(value)
const absent: Check = value => value === undefined
const optional = (check: Check): Check => (value, limits) => value === undefined || check(value, limits)
const json = (limit: 'json' | 'value'): Check => (value, limits) => jsonSize(value, limits[limit]) !== undefined
const list = (check: Check, most: (limits: Limits) => number): Check => (value, limits) =>
  Array.isArray(value) && value.length <= most(limits) && value.every(item => check(item, limits))

const id = text()
const address = optional(text(2048))

const tabMessages: Record<TabMessage['type'], Shape[]> = {
  hello: [
    { protocol: is(PROTOCOL), account: text(1024), tab: id, visible: flag, online: flag },
    // Another protocol may shape the rest differently. The core refuses it by its number.
    { protocol: value => count(value, LIMITS) && value !== PROTOCOL }
  ],
  subscribe: [{ id: count, query: json('json') }],
  unsubscribe: [{ id: count }],
  register: [{}],
  command: [{ sender: number, seq: number, settled: optional(count), command: json('json') }],
  inquire: [{ sender: number, seq: number }],
  settled: [{ sender: number, seq: count }],
  visible: [{ visible: flag }],
  online: [{ online: flag }],
  ping: [{ id: count }]
}

const coreMessages: Record<CoreMessage['type'], Shape[]> = {
  welcome: [{ instance: id, generation: count }],
  standby: [{ instance: id, address, silent: flag, readable: flag }],
  retired: [{ reason: is('outdated', 'superseded', 'failed') }],
  sender: [{ sender: number }],
  snapshot: [{ id: count, generation: count, sequence: count, value: json('value') }],
  result: [
    { sender: number, seq: number, ok: is(true), value: json('value') },
    {
      sender: number, seq: number, ok: is(false),
      error: value => typeof value === 'string' && value.length <= ERROR_LENGTH,
      applied: is(false, 'untouched', null), gone: optional(flag)
    }
  ],
  pong: [{ id: count }]
}

const peerMessages: Record<PeerMessage['type'], Shape[]> = {
  arrive: [{ instance: id, build: count, probe: count }],
  held: [
    { instance: id, build: count, address, to: id, probe: count },
    { instance: id, build: count, address, to: absent, probe: absent }
  ],
  changed: [{ instance: id, tables: list(value => typeof value === 'string', () => 1024) }]
}

function read<Message extends { type: string }>(
  messages: Record<string, Shape[]>, data: unknown, limits: Limits
): Message | undefined {
  if (typeof data !== 'object' || data === null || Array.isArray(data)) return
  const fields = data as Record<string, unknown>
  if (typeof fields.type !== 'string' || !Object.hasOwn(messages, fields.type)) return
  const fits = messages[fields.type]!.some(shape =>
    Object.entries(shape).every(([name, check]) => check(fields[name], limits)))
  return fits ? data as Message : undefined
}

export const readTabMessage = (data: unknown, limits: Limits) => read<TabMessage>(tabMessages, data, limits)
export const readCoreMessage = (data: unknown, limits: Limits) => read<CoreMessage>(coreMessages, data, limits)
export const readPeerMessage = (data: unknown) => read<PeerMessage>(peerMessages, data, LIMITS)

/**
 * The sender and number of a command that `readTabMessage` refused for its
 * body alone. The core answers it, so that the tab's promise does not wait
 * for nothing.
 */
export function refusedCommand(data: unknown) {
  const fields = data as { type?: unknown; sender?: unknown; seq?: unknown } | null
  return typeof fields === 'object' && fields?.type === 'command' &&
    number(fields.sender, LIMITS) && number(fields.seq, LIMITS)
    ? { sender: fields.sender as number, seq: fields.seq as number }
    : undefined
}
