import { startCore } from '../../whit-core.js'
import { memoryStorage } from '../../whit-core-memory.js'
import { openTab, type CoreHost, type Tab } from '../../whit-core-tab.js'
import { notes, type Note } from './notes.js'

function until(tab: Tab, state: string) {
  return new Promise<void>(resolve => {
    const check = () => { if (tab.status.getSnapshot().state === state) resolve() }
    tab.status.subscribe(check)
    check()
  })
}

/** Two cores in the page itself, on plain message channels and one memory storage. */
export async function inline() {
  const account = `inline-${crypto.randomUUID()}`
  const storage = memoryStorage()
  const place = (build: number): CoreHost => {
    const core = startCore({ account, build, storage, model: notes, holderTimeout: 200 })
    return {
      open() {
        const { port1, port2 } = new MessageChannel()
        core.connect(port2)
        return { port: port1, close: () => port1.close() }
      }
    }
  }
  const first = openTab({ account, host: place(1), timeout: 1000 })
  await until(first, 'active')
  // The same opId is the same command, while it waits and right after its reply.
  const [one, twice] = await Promise.all(['op-1', 'op-1'].map(opId =>
    first.send<{ text: string }>({ append: { id: 'n', text: 'x' } }, opId)))
  const again = await first.send<{ text: string }>({ append: { id: 'n', text: 'x' } }, 'op-1')
  const refused = await first.send({ append: { id: 'n', text: '!' }, refuse: true })
    .catch(error => `${error.reason}: ${error.message}`)

  const second = openTab({ account, host: place(2), timeout: 1000 })
  await Promise.all([until(second, 'active'), until(first, 'outdated')])
  const list = second.source<Note[] | undefined>({ list: '' }, undefined)
  await new Promise<void>(resolve => list.subscribe(resolve))
  // What the first core would do if it woke up now.
  const late = await storage.write(1, [{ table: 'notes', key: 'n' }], tx => tx.put('notes', 'n', 'late'))
    .catch(error => error.name)
  const after = await second.send<{ text: string }>({ append: { id: 'n', text: 'y' } })
  const result = {
    one: one!.text, twice: twice!.text, again: again.text, refused, late, after: after.text,
    seen: list.getSnapshot(),
    generations: [first.status.getSnapshot().generation, second.status.getSnapshot().generation],
    old: await first.send({ append: { id: 'n', text: 'z' } }).catch(error => error.reason)
  }
  first.close()
  second.close()
  return result
}
