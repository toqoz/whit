import { startCore, type Core } from '../../whit-core.js'
import { memoryDisk, storageOn, type Disk } from '../../whit-core-memory.js'
import { coreLock, type Retired } from '../../whit-core-protocol.js'
import { openTab, type CoreError, type CoreHost, type Tab } from '../../whit-core-tab.js'
import { notes } from './notes.js'
import { sleep } from './world.js'

/**
 * Start cores, steal the account, bring in a newer build, end cores without
 * warning, close tabs, lose replies or hold them back, hold back what a tab
 * says it has settled, fail posts and writes, fail a write half way, cancel,
 * send commands that reach for the core's tables, bring back old claims of
 * the account, move the cores' clock forwards and back by any amount, and
 * send commands and ask about them again by opId from any tab, in an order
 * drawn from a seed. Every call to the disk waits until the schedule lets it
 * go, so a core can stop at any of them while the others move on.
 *
 * Checked at every step:
 * - a generation belongs to one core, and only the latest generation writes
 * - a write by the core that holds the account lock is never refused as stale
 * Checked once the schedule has run out, the faults stop and every call is let go:
 * - exactly one core is active, it has the highest build, and it can write
 * - no command was applied more than once, whatever the clock did and
 *   whichever tabs asked about it again
 * - a command a tab heard was applied is in the note once, and one it heard
 *   "not applied" for is not
 * - a write that failed stored nothing, and no command changed the core's tables
 * - every promise of `send` has settled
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

export async function race(seed: number, steps = 160) {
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
        if (faults.partial) {
          // One row in the middle cannot be copied. The commit must fail with nothing stored.
          faults.partial--
          log.push(`${core} fails in the middle of a write`)
          rows = [...rows.slice(0, -1), ['junk', 'x', () => {}], ...rows.slice(-1)]
        }
        if (faults.commits) {
          faults.commits--
          log.push(`${core} could not write`)
          throw new Error('disk full')
        }
        try {
          await disk.commit(generation, rows)
        } catch (error) {
          if ((error as Error).name === 'StaleGeneration' && holder === core) {
            violations.push(`${core} holds the account and its write at generation ${generation} was stale`)
          }
          throw error
        }
        const note = rows.find(row => row[0] === 'notes')?.[2]
        if (typeof note === 'string') log.push(`${core} wrote ${note.slice(note.lastIndexOf('<'))} at ${generation}`)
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
          model: meddling,
          holderTimeout: 100,
          // `deadline` is for the heads before senders had numbers, which this file also runs against.
          limits, retention: RETENTION, now: clock, ...({ deadline: 5000 } as object),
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

  // The cores' clock, which the schedule can move past the time they keep a record.
  const RETENTION = 60_000
  let shift = 0
  const clock = () => Date.now() + shift
  // Some schedules let a tab have only a few commands waiting, and a sender keep only a few outcomes.
  const limits = next() < 0.4 ? { pending: 4 } : {}

  /** Faults the schedule arms. Each takes effect once. */
  const faults = { commits: 0, posts: 0, partial: 0 }

  /** The notes, with commands that try to drop a record of the core. */
  const meddling: typeof notes = {
    ...notes,
    writes: command =>
      [...notes.writes(command), ...(command.poke === 'openly' ? [{ table: 'whit.senders', key: '1' }] : [])],
    apply(tx, command) {
      if (command.poke) {
        try {
          tx.delete('whit.senders', '1')
        } catch (error) {
          if (command.poke !== 'quietly') throw error
        }
      }
      return notes.apply(tx, command)
    }
  }
  interface Seat { tab: Tab; build: number; drops: number; slow: number; open: boolean }
  const tabs: Seat[] = []

  function host(address: string, seat: () => Seat | undefined): CoreHost {
    return {
      open(to) {
        // A tab replaces a holder that is silent. Keep the number of cores bounded.
        const target = to.steal && cores.size < 12 ? start(cores.get(address)!.build, true) : to.address ?? address
        const { port1, port2 } = new MessageChannel()
        // The way to the tab can lose a reply.
        const relay = new MessageChannel()
        port1.onmessage = ({ data }) => {
          const mine = seat()
          if (data.type === 'result' && mine && mine.drops) {
            mine.drops--
            return log.push(`dropped the reply to ${data.opId}`)
          }
          // Later than the tab waits before it sends the command again.
          if (data.type === 'result' && mine && mine.slow) {
            mine.slow--
            return void setTimeout(() => relay.port1.postMessage(data), 1200)
          }
          relay.port1.postMessage(data)
        }
        relay.port1.onmessage = ({ data }) => {
          // "I have these results" can arrive late, after other tabs sent the same commands again.
          if (data.type === 'settled') setTimeout(() => port1.postMessage(data), Math.floor(next() * 300))
          else port1.postMessage(data)
        }
        // The core's own post can fail, as for a value that cannot be copied.
        cores.get(target)!.core.connect(Object.create(port2, {
          postMessage: {
            value(message: { type: string; ok?: boolean; opId?: string }) {
              if (message.type === 'result' && message.ok && faults.posts) {
                faults.posts--
                log.push(`${target} could not post the reply to ${message.opId}`)
                throw new DOMException('could not be cloned', 'DataCloneError')
              }
              port2.postMessage(message)
            }
          },
          onmessage: { set(handler) { port2.onmessage = handler } },
          close: { value: () => port2.close() }
        }))
        return { port: relay.port2, address: target, close: () => { relay.port2.close(); port1.close() } }
      }
    }
  }

  function seatAt(address: string, build: number) {
    const seat: Seat = {
      build, drops: 0, slow: 0, open: true,
      tab: openTab({
        // A short deadline ends many commands without an outcome, which the schedule then asks about again.
        account, host: host(address, () => seat), timeout: 200, deadline: 600, limits,
        // For the heads before senders had numbers, where a tab told the time too.
        ...({ retention: RETENTION, now: clock } as object)
      })
    }
    // A subscription makes the core read between a commit and its reply, where it can stop.
    seat.tab.source({ list: '' }, undefined).subscribe(() => {})
    tabs.push(seat)
    return seat
  }

  /** One command: a call of `send`, and every later call that asks about it by its opId. */
  interface Sent {
    token: string
    /** From a rejection that could not say whether it was applied. Any tab can ask again with it. */
    opId?: string
    /** The model refuses this one, or it meddles with the core's tables. Either way it must never be stored. */
    refuse: boolean
    poke?: 'openly' | 'undeclared' | 'quietly'
    /** Promises not settled yet. */
    waiting: number
    applied: boolean
    refused: boolean
  }
  const sent: Sent[] = []
  const cancels: AbortController[] = []
  function write(seat: Seat, entry?: Sent, poke?: Sent['poke']) {
    if (!entry) {
      entry = {
        token: `<${sent.length}>`, refuse: !poke && next() < 0.15, poke, waiting: 0, applied: false, refused: false
      }
      sent.push(entry)
    } else log.push(`ask about ${entry.token} again as ${entry.opId}`)
    const command = entry
    command.waiting++
    const control = new AbortController()
    cancels.push(control)
    seat.tab.send(
      { append: { id: 'n', text: command.token }, refuse: command.refuse, ...(command.poke ? { poke: command.poke } : {}) },
      command.opId, { signal: control.signal }
    ).then(
      () => { command.applied = true },
      (error: CoreError) => {
        if (error.applied === undefined && error.opId) command.opId ??= error.opId
        if (error.applied === false) {
          command.refused = true
          log.push(`${command.token} was refused: ${error.message}`)
        }
      }
    ).finally(() => { command.waiting-- })
  }

  /**
   * Ask about a command again by its opId from any tab, as an app does that
   * kept it: while another tab asks too, after another tab has the answer,
   * after its sender was retired, and from a tab that has no core or is second.
   */
  function again() {
    const open = tabs.filter(seat => seat.open)
    const named = sent.filter(entry => entry.opId)
    if (open.length && named.length) write(pick(open), pick(named))
  }

  // Claims of the account as they were made, to bring back later.
  const claims: unknown[] = []
  const listener = new Channel(`whit:${account}`)
  listener.onmessage = ({ data }) => { if (data.type === 'held') claims.push(data) }

  let builds = 1
  for (let step = 0; step < steps; step++) {
    const roll = next()
    const open = tabs.filter(seat => seat.open)
    if (roll < 0.05 && cores.size < 8) {
      // A newer build appears now and then, and old tabs keep opening after it.
      if (next() < 0.25) builds++
      const build = next() < 0.7 ? builds : Math.max(1, builds - 1)
      seatAt(start(build, next() < 0.35), build)
    } else if (roll < 0.45 && held.length) {
      const index = Math.floor(next() * held.length)
      const [call] = held.splice(index, 1)
      log.push(`let ${call!.core} ${call!.call}`)
      call!.go()
    } else if (roll < 0.48 && kills.size) {
      pick([...kills.values()])()
    } else if (roll < 0.51 && open.length > 1) {
      const seat = pick(open)
      log.push('close a tab')
      seat.open = false
      seat.tab.close()
    } else if (roll < 0.54 && open.length) {
      pick(open).drops++
    } else if (roll < 0.56 && open.length) {
      pick(open).slow += 3
    } else if (roll < 0.59) {
      // Forwards past the time a sender is kept, back again, a little, or far.
      const by = pick([RETENTION + 1, -(RETENTION + 1), Math.round(RETENTION / 3), -Math.round(RETENTION / 3), RETENTION * 10])
      log.push(`the clock moves by ${by}`)
      shift += by
    } else if (roll < 0.62 && cancels.length) {
      cancels.splice(Math.floor(next() * cancels.length), 1)[0]!.abort()
    } else if (roll < 0.63) {
      faults.posts++
    } else if (roll < 0.64) {
      faults.commits++
    } else if (roll < 0.65) {
      faults.partial++
    } else if (roll < 0.66) {
      // A command that tries to drop what the core knows of a sender.
      const active = open.filter(({ tab }) => tab.status.getSnapshot().state === 'active')
      if (active.length) write(pick(active), undefined, pick(['openly', 'undeclared', 'quietly'] as const))
    } else if (roll < 0.67 && claims.length) {
      log.push('an old claim arrives')
      listener.postMessage(pick(claims))
    } else if (roll < 0.82) {
      again()
    } else if (open.length) {
      // From any tab. One without a core keeps the command until it has one, or until its deadline.
      write(pick(open))
    }
    // Mostly at once. Now and then long enough for a deadline to pass and for a tab to send again.
    await sleep(Math.floor(next() < 0.06 ? 100 + next() * 250 : next() * 4))
  }
  // Tabs of an older build can only ask for a reload, so end with one of the newest.
  const newest = Math.max(1, ...tabs.map(({ build }) => build))
  if (!tabs.some(seat => seat.open && seat.build === newest)) seatAt(start(newest, false), newest)

  // Let everything go, stop the faults and wait for the cores to settle.
  free = true
  for (const call of held.splice(0)) call.go()
  kills.clear()
  faults.commits = faults.posts = faults.partial = 0
  for (const seat of tabs) seat.drops = seat.slow = 0
  const open = tabs.filter(seat => seat.open)
  const states = () => open.map(({ tab }) => tab.status.getSnapshot().state)
  const settled = () => states().filter(state => state === 'active').length >= 1 &&
    !states().includes('connecting') && sent.every(entry => !entry.waiting)
  let quiet = 0
  for (const end = Date.now() + 8000; Date.now() < end && quiet < 6;) {
    quiet = settled() ? quiet + 1 : 0
    await sleep(50)
  }

  const active = open.filter(({ tab }) => tab.status.getSnapshot().state === 'active')
  const highest = Math.max(...tabs.map(({ build }) => build))
  const generations = new Set(active.map(({ tab }) => tab.status.getSnapshot().generation))
  if (!active.length) violations.push(`no tab is active: ${states().join(' ')}`)
  // Tabs in one SharedWorker share a core. Two generations would be two cores.
  else if (generations.size !== 1) violations.push(`tabs are active at generations ${[...generations].join(' and ')}`)
  else if ([...generations][0] !== latest) violations.push(`the active core is at ${[...generations][0]}, the disk at ${latest}`)
  if (active.some(({ build }) => build !== highest)) violations.push(`a build below ${highest} is active`)
  for (const { tab, build } of open) {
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
  if ((await disk.read([{ table: 'junk' }])).length) violations.push('a write that failed left rows behind')
  for (const { token, refuse, poke, applied, refused, waiting } of sent) {
    const times = text.split(token).length - 1
    if (waiting) violations.push(`a promise for ${token} never settled`)
    if (refuse && times) violations.push(`${token} is stored though the model refuses it`)
    if (poke && times) violations.push(`${token} is stored though it meddled with the core's tables`)
    // Whatever the clock did, and whoever asked again.
    if (times > 1) violations.push(`${token} was applied ${times} times`)
    if (applied && times !== 1) violations.push(`${token} resolved and is stored ${times} times`)
    if (refused && times !== 0) violations.push(`${token} was called not applied and is stored ${times} times`)
  }
  const final = states()
  for (const { tab } of tabs) tab.close()
  listener.close()
  return violations.length ? { seed, violations, log, states: final } : undefined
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
