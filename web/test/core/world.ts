import { startCore, type Core, type CoreOptions, type Model, type Storage } from '../../whit-core.js'
import { memoryDisk, storageOn, type Disk } from '../../whit-core-memory.js'
import type { CoreMessage, Retired } from '../../whit-core-protocol.js'
import { openTab, type CoreHost, type Tab, type TabOptions } from '../../whit-core-tab.js'
import { notes } from './notes.js'

export const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))

export function deferred<T = void>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(yes => { resolve = yes })
  return { promise, resolve }
}

/** Wait for a tab's state, or give up and say which state it has. */
export function until(tab: Tab, state: string, ms = 3000) {
  return new Promise<string>(resolve => {
    const check = () => {
      if (tab.status.getSnapshot().state !== state) return
      stop()
      clearTimeout(timer)
      resolve(state)
    }
    const stop = tab.status.subscribe(check)
    const timer = setTimeout(() => { stop(); resolve(tab.status.getSnapshot().state) }, ms)
    check()
  })
}

/** Hold a disk's calls back until the test lets each one go. */
export function gated(inner: Disk, hold: (call: keyof Disk) => Promise<void> | undefined): Disk {
  const wrap = <K extends keyof Disk>(call: K) => (async (...args: unknown[]) => {
    await hold(call)
    return (inner[call] as (...args: unknown[]) => unknown)(...args)
  }) as Disk[K]
  return { generation: wrap('generation'), open: wrap('open'), read: wrap('read'), commit: wrap('commit') }
}

type Start = Partial<Pick<CoreOptions<never, never, never, never>,
  'build' | 'steal' | 'standby' | 'locks' | 'onEnvironment' | 'holderTimeout' | 'limits' | 'retention' | 'now' |
  'deadline'>> & {
  storage?: Storage
  /** In place of the notes. */
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  model?: Model<any, unknown, any, unknown>
  /** Make the core's postMessage throw for these messages, as for a value that cannot be copied. */
  failPost?: (message: CoreMessage) => boolean
}

// A test can stop a core from saying anything more to the other cores.
const muted = new WeakSet<object>()
let starting: object | undefined
const Channel = globalThis.BroadcastChannel
globalThis.BroadcastChannel = class extends Channel {
  owner = starting
  override postMessage(message: unknown) {
    if (!this.owner || !muted.has(this.owner)) super.postMessage(message)
  }
}

/**
 * Cores in this page, addressed like SharedWorkers. A core that lost the
 * account starts again at its address, as `serve` does in a worker.
 */
export function world(options: { shared?: boolean; holderTimeout?: number } = {}) {
  const shared = options.shared ?? true
  const account = `world-${crypto.randomUUID()}`
  const disk = memoryDisk()
  const cores = new Map<string, { core: Core; start: Start; owner: object }>()
  const stops: [address: string, reason: Retired][] = []
  const tabs: Tab[] = []

  function start(start: Start = {}) {
    const address = `core-${cores.size + 1}`
    const run = (steal: boolean) => cores.set(address, {
      start,
      owner: starting = {},
      core: startCore({
        holderTimeout: options.holderTimeout ?? 50,
        ...start,
        account,
        build: start.build ?? 1,
        storage: start.storage ?? storageOn(disk),
        model: start.model ?? notes,
        address: shared ? address : undefined,
        steal,
        onStop(reason) {
          stops.push([address, reason])
          if (reason === 'superseded') run(false)
        }
      })
    })
    run(start.steal ?? false)
    return address
  }

  /** `drop` removes messages on their way from the core to the tab, and `delay` holds them for some ms. */
  function host(
    address: string, drop?: (message: CoreMessage) => boolean, delay?: (message: CoreMessage) => number,
    tap?: (message: { type: string }) => void
  ): CoreHost {
    return {
      open(to) {
        const target = to.steal ? start({ ...cores.get(address)!.start, steal: true }) : to.address ?? address
        const { port1, port2 } = new MessageChannel()
        let tab = port1
        if (drop || delay || tap) {
          const relay = new MessageChannel()
          port1.onmessage = ({ data }) => {
            if (drop?.(data)) return
            const wait = delay?.(data)
            if (wait) setTimeout(() => relay.port1.postMessage(data), wait)
            else relay.port1.postMessage(data)
          }
          relay.port1.onmessage = ({ data }) => {
            tap?.(data)
            port1.postMessage(data)
          }
          tab = relay.port2
        }
        const { core, start: { failPost } } = cores.get(target)!
        core.connect(failPost ? Object.create(port2, {
          postMessage: {
            value(message: CoreMessage) {
              if (failPost(message)) throw new DOMException('could not be cloned', 'DataCloneError')
              port2.postMessage(message)
            }
          },
          onmessage: { set(handler) { port2.onmessage = handler } },
          close: { value: () => port2.close() }
        }) : port2)
        return { port: tab, address: shared ? target : undefined, close: () => tab.close() }
      }
    }
  }

  function tab(address: string, more: Partial<TabOptions> & {
    drop?: (message: CoreMessage) => boolean
    delay?: (message: CoreMessage) => number
    /** Sees what the tab sends to the core. */
    tap?: (message: { type: string }) => void
  } = {}) {
    const opened = openTab({ account, timeout: 30_000, deadline: 300_000, ...more, host: host(address, more.drop, more.delay, more.tap) })
    tabs.push(opened)
    return opened
  }

  return {
    account, disk, stops, start, tab,
    core: (address: string) => cores.get(address)!.core,
    /** From now on the other cores hear nothing from this one. */
    mute: (address: string) => { muted.add(cores.get(address)!.owner) },
    /** The text of a note as stored, without asking a core. */
    text: async (id: string) => (await disk.read([{ table: 'notes', key: id }]))[0]?.[2] as string | undefined,
    close() { for (const tab of tabs) tab.close() }
  }
}
