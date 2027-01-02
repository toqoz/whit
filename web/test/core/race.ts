import { startCore, type Core } from '../../whit-core.js'
import { memoryDisk, storageOn, type Disk } from '../../whit-core-memory.js'
import { coreLock, type Retired } from '../../whit-core-protocol.js'
import { openTab, type CoreError, type CoreHost, type Tab } from '../../whit-core-tab.js'
import { notes } from './notes.js'
import { sleep } from './world.js'

/**
 * Start cores, steal the account, bring in a newer build, end cores without
 * warning and write, in an order drawn from a seed. Every call to the disk
 * waits until the schedule lets it go, so a core can stop at any of them
 * while the others move on.
 *
 * Checked at every step:
 * - a generation belongs to one core, and only the latest generation writes
 * - a write by the core that holds the account lock is never refused as stale
 * Checked once the schedule has run out and every call is let go:
 * - exactly one core is active, it has the highest build, and it can write
 * - every command that resolved is in the note once, and no refused one is
 */

function random(seed: number) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

/** One run of a core. Ending it frees its locks and leaves its disk calls unanswered, as a crash does. */
interface Life { dead: boolean; died: Promise<void>; end(): void }

// A core that ended says nothing more to the other cores either.
let starting: Life | undefined
const Channel = globalThis.BroadcastChannel
globalThis.BroadcastChannel = class extends Channel {
  life = starting
  override postMessage(message: unknown) {
    if (!this.life?.dead) super.postMessage(message)
  }
}

export async function race(seed: number, steps = 80) {
  const next = random(seed)
  const pick = <T>(items: T[]) => items[Math.floor(next() * items.length)]!
  const account = `race-${seed}-${crypto.randomUUID()}`
  const disk = memoryDisk()
  const violations: string[] = []
  const log: string[] = []

  /** The core whose request for the account lock was granted last and has not ended. */
  let holder: string | undefined
  /** Which core opened each generation. */
  const opened = new Map<number, string>()
  let latest = 0
  let free = false
  const held: { core: string; call: string; go(): void }[] = []

  function life(): Life {
    let end!: () => void
    const died = new Promise<void>(resolve => { end = resolve })
    const life = { dead: false, died, end() { life.dead = true; end() } }
    return life
  }
  const never = new Promise<never>(() => {})

  function gatedDisk(core: string, life: Life): Disk {
    const wait = async (call: string) => {
      if (!free && !life.dead) await new Promise<void>(go => held.push({ core, call, go }))
      if (life.dead) await never
    }
    return {
      async generation() {
        await wait('generation')
        return disk.generation()
      },
      async open(build, observed, signal) {
        await wait('open')
        const generation = await disk.open(build, observed, signal)
        if (opened.has(generation)) violations.push(`generation ${generation} opened twice`)
        opened.set(generation, core)
        latest = generation
        log.push(`${core} opened ${generation}`)
        return generation
      },
      async read(needs) {
        await wait('read')
        return disk.read(needs)
      },
      async commit(generation, rows) {
        await wait('commit')
        try {
          await disk.commit(generation, rows)
        } catch (error) {
          if ((error as Error).name === 'StaleGeneration' && holder === core) {
            violations.push(`${core} holds the account and its write at generation ${generation} was stale`)
          }
          throw error
        }
        if (opened.get(generation) !== core || generation !== latest) {
          violations.push(`${core} wrote at generation ${generation}, opened by ${opened.get(generation)}, latest ${latest}`)
        }
      }
    }
  }

  function locksOf(core: string, life: Life): LockManager {
    const name = coreLock(account)
    return {
      query: () => navigator.locks.query(),
      request(asked: string, ...rest: unknown[]) {
        const callback = rest.pop() as (lock: Lock | null) => unknown
        const options = (rest[0] ?? {}) as LockOptions
        if (asked !== name) {
          return navigator.locks.request(asked, options, lock => Promise.race([callback(lock), life.died]))
        }
        return navigator.locks.request(asked, options, async lock => {
          if (life.dead) return
          holder = core
          log.push(`${core} got the lock`)
          try {
            return await Promise.race([callback(lock), life.died])
          } finally {
            if (holder === core) holder = undefined
          }
        })
      }
    } as LockManager
  }

  const cores = new Map<string, { core: Core; build: number; life: Life }>()
  const tabs: { tab: Tab; build: number }[] = []
  const stops: [string, Retired][] = []

  function start(build: number, steal: boolean) {
    const address = `c${cores.size + 1}`
    const run = (steal: boolean) => {
      const mine = starting = life()
      cores.set(address, {
        build,
        life: mine,
        core: startCore({
          account, build, steal, address,
          storage: storageOn(gatedDisk(address, mine)),
          locks: locksOf(address, mine),
          model: notes,
          holderTimeout: 100,
          onStop(reason) {
            if (mine.dead) return
            stops.push([address, reason])
            log.push(`${address} stopped: ${reason}`)
            if (reason === 'superseded') run(false)
          }
        })
      })
      starting = undefined
    }
    log.push(`start ${address} build ${build}${steal ? ' stealing' : ''}`)
    run(steal)
    /** End this core as a crashed worker would, and start the next one at its address. */
    kills.set(address, () => {
      log.push(`kill ${address}`)
      cores.get(address)!.life.end()
      run(false)
    })
    return address
  }
  const kills = new Map<string, () => void>()

  function host(address: string): CoreHost {
    return {
      open(to) {
        // A tab replaces a holder that is silent. Keep the number of cores bounded.
        const target = to.steal && cores.size < 12 ? start(cores.get(address)!.build, true) : to.address ?? address
        const { port1, port2 } = new MessageChannel()
        cores.get(target)!.core.connect(port2)
        return { port: port1, address: target, close: () => port1.close() }
      }
    }
  }

  const sent: { token: string; outcome?: 'applied' | 'refused' | 'unknown' }[] = []
  function write(tab: Tab) {
    const entry: (typeof sent)[number] = { token: `<${sent.length}>` }
    sent.push(entry)
    tab.send({ append: { id: 'n', text: entry.token } }).then(
      () => { entry.outcome = 'applied' },
      (error: CoreError) => { entry.outcome = error.applied === false ? 'refused' : 'unknown' })
  }

  let builds = 1
  for (let step = 0; step < steps; step++) {
    const roll = next()
    if (roll < 0.12 && cores.size < 8) {
      // A newer build appears now and then, and old tabs keep opening after it.
      if (next() < 0.25) builds++
      const build = next() < 0.7 ? builds : Math.max(1, builds - 1)
      const address = start(build, next() < 0.35)
      const tab = openTab({ account, host: host(address), timeout: 500 })
      // A subscription makes the core read between a commit and its reply, where it can stop.
      tab.source({ list: '' }, undefined).subscribe(() => {})
      tabs.push({ tab, build })
    } else if (roll < 0.55 && held.length) {
      const index = Math.floor(next() * held.length)
      const [call] = held.splice(index, 1)
      log.push(`let ${call!.core} ${call!.call}`)
      call!.go()
    } else if (roll < 0.62 && kills.size) {
      pick([...kills.values()])()
    } else if (roll < 0.9) {
      const active = tabs.filter(({ tab }) => tab.status.getSnapshot().state === 'active')
      if (active.length) write(pick(active).tab)
    }
    await sleep(Math.floor(next() * 4))
  }
  if (!tabs.length) tabs.push({ tab: openTab({ account, host: host(start(builds, false)), timeout: 500 }), build: builds })

  // Let everything go and wait for the cores to settle.
  free = true
  for (const call of held.splice(0)) call.go()
  kills.clear()
  const states = () => tabs.map(({ tab }) => tab.status.getSnapshot().state)
  const settled = () => states().filter(state => state === 'active').length >= 1 &&
    !states().includes('connecting') && sent.every(entry => entry.outcome)
  let quiet = 0
  for (const end = Date.now() + 8000; Date.now() < end && quiet < 6;) {
    quiet = settled() ? quiet + 1 : 0
    await sleep(50)
  }

  const active = tabs.filter(({ tab }) => tab.status.getSnapshot().state === 'active')
  const highest = Math.max(...tabs.map(({ build }) => build))
  const generations = new Set(active.map(({ tab }) => tab.status.getSnapshot().generation))
  if (!active.length) violations.push(`no tab is active: ${states().join(' ')}`)
  // Tabs in one SharedWorker share a core. Two generations would be two cores.
  else if (generations.size !== 1) violations.push(`tabs are active at generations ${[...generations].join(' and ')}`)
  else if ([...generations][0] !== latest) violations.push(`the active core is at ${[...generations][0]}, the disk at ${latest}`)
  if (active.some(({ build }) => build !== highest)) violations.push(`a build below ${highest} is active`)
  for (const { tab, build } of tabs) {
    const state = tab.status.getSnapshot().state
    if (build < highest && state !== 'outdated') violations.push(`a tab of build ${build} is ${state}, not outdated`)
  }
  if (active.length) {
    const last = await Promise.race([
      active[0]!.tab.send({ append: { id: 'n', text: '<end>' } }).then(() => 'applied', error => String(error.message)),
      sleep(3000).then(() => 'no reply')
    ])
    if (last !== 'applied') violations.push(`the last write: ${last}`)
  }
  const text = (await disk.read([{ table: 'notes', key: 'n' }]))[0]?.[2] as string | undefined ?? ''
  for (const { token, outcome } of sent) {
    const times = text.split(token).length - 1
    if (outcome === 'applied' && times !== 1) violations.push(`${token} resolved and is stored ${times} times`)
    if (outcome === 'refused' && times !== 0) violations.push(`${token} was refused and is stored ${times} times`)
    if (outcome === undefined) violations.push(`${token} never settled`)
    if (times > 1) violations.push(`${token} is stored ${times} times`)
  }
  for (const { tab } of tabs) tab.close()
  return violations.length ? { seed, violations, log, states: states() } : undefined
}

/** Run seeds from `first`, a few at a time, and return the schedules that broke a rule. */
export async function races(first: number, count: number, steps?: number) {
  const failed = []
  for (let seed = first; seed < first + count; seed += 8) {
    const batch = Array.from({ length: Math.min(8, first + count - seed) }, (_, i) => race(seed + i, steps))
    failed.push(...(await Promise.all(batch)).filter(Boolean))
  }
  return failed
}
