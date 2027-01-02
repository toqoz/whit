import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { chromium, firefox, webkit } from 'playwright-core'
import { createServer } from 'vite'

// WHIT_BROWSER=webkit or firefox runs the same tests in another engine.
const engine = process.env.WHIT_BROWSER ?? 'chromium'

let server
before(async () => {
  server = await createServer({ logLevel: 'error', server: { host: '127.0.0.1', port: 0, hmr: false } })
  await server.listen()
})
after(() => server.close())

/** One browser profile. Its pages are the tabs. */
async function profile(t) {
  const browser = await { chromium, firefox, webkit }[engine].launch({
    executablePath: engine === 'chromium' ? process.env.CHROMIUM : undefined
  })
  t.after(() => browser.close())
  const context = await browser.newContext()
  const errors = []
  /** Open the test page. Short timeouts keep a replaced core quick. */
  const open = async (query = '') => {
    const page = await context.newPage()
    page.on('pageerror', error => errors.push(error.message))
    await page.goto(`${server.resolvedUrls.local[0]}test/core/?timeout=500&${query}`)
    await page.waitForFunction(() => globalThis.app)
    return page
  }
  return { context, open, errors }
}

const state = (page, expected) =>
  page.waitForFunction(expected => app.status().state === expected, expected)
const status = page => page.evaluate(() => app.status())
const generation = async page => (await status(page)).generation
const append = (page, id, text, fault) =>
  page.evaluate(([id, text, fault]) => app.append(id, text, fault), [id, text, fault])
/** Wait until the page lists exactly these notes, as `id=text` joined by spaces. */
const lists = (page, expected, filter = '') => page.waitForFunction(([expected, filter]) =>
  (app.list(filter) ?? []).map(note => `${note.id}=${note.text}`).join(' ') === expected &&
  app.list(filter) !== undefined, [expected, filter])
const stats = page => page.evaluate(() => app.stats())
/** Read again until the value passes. A page cannot wait for a promise itself. */
async function eventually(read, passes) {
  for (const end = Date.now() + 15000; ;) {
    const value = await read()
    if (passes(value)) return value
    assert.ok(Date.now() < end, `still ${JSON.stringify(value)}`)
    await new Promise(resolve => setTimeout(resolve, 50))
  }
}

test(`two tabs on one core in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const [a, b] = [await open(), await open()]
  await Promise.all([state(a, 'active'), state(b, 'active')])
  assert.equal(await generation(a), await generation(b))

  await t.test('an edit in either tab reaches both, and neither is lost', async () => {
    assert.equal(await append(a, 'n1', 'x'), 'x')
    assert.equal(await append(b, 'n1', 'y'), 'xy')
    assert.equal(await append(b, 'n2', 'z'), 'z')
    for (const page of [a, b]) {
      await lists(page, 'n1=xy n2=z')
      await page.waitForFunction(() => app.pending() === 2)
      assert.equal(await page.locator('#notes').innerText(), 'n1: xy\nn2: z')
    }
  })

  await t.test('a query both tabs show is read once for a change', async () => {
    const read = async () => (await stats(a)).reads['{"list":""}']
    const before = await read()
    await append(a, 'n2', '!')
    for (const page of [a, b]) await lists(page, 'n1=xy n2=z!')
    assert.equal(await read(), before + 1)
  })

  await t.test('a value that did not change is not sent again', async () => {
    await lists(a, '', 'none')
    const published = await a.evaluate(() => app.published('none'))
    await append(b, 'n2', '?')
    await lists(a, 'n1=xy n2=z!?')
    assert.equal(await a.evaluate(() => app.published('none')), published)
  })

  await t.test('a closed tab is no longer read for, and the other goes on', async () => {
    await lists(a, 'n1=xy', 'xy')
    // WebKit starts the worker again here, and its counters with it.
    const read = async () => (await stats(b)).reads['{"list":"xy"}'] ?? 0
    const before = await read()
    assert.ok(before > 0)
    await a.close()
    // The core learns it from the tab's lock, some time after the page is gone.
    await b.waitForTimeout(500)
    assert.equal(await append(b, 'n1', '+'), 'xy+')
    assert.ok(await read() <= before)
    const c = await open()
    await lists(c, 'n1=xy+ n2=z!?')
    assert.equal(await generation(c), await generation(b))
    assert.equal(await append(c, 'n3', 'c'), 'c')
    await lists(b, 'n1=xy+ n2=z!? n3=c')
  })
  assert.deepEqual(errors, [])
})

for (const host of ['shared', 'dedicated']) {
  test(`a ${host} core that ends around a commit in ${engine}`, { timeout: 60000 }, async t => {
    const { open, errors } = await profile(t)
    const a = await open(`host=${host}`)
    await state(a, 'active')
    const first = await generation(a)
    assert.equal(await append(a, 'n', 'x'), 'x')

    await t.test('after the commit and before the reply, the command sent again is not applied twice', async () => {
      assert.equal(await append(a, 'n', 'y', { die: 'after', only: first }), 'xy')
      assert.equal(await generation(a), first + 1)
      await lists(a, 'n=xy')
    })
    await t.test('before the commit, the next core applies it once', async () => {
      assert.equal(await append(a, 'n', 'z', { die: 'before', only: first + 1 }), 'xyz')
      assert.equal(await generation(a), first + 2)
      await lists(a, 'n=xyz')
      await a.waitForFunction(() => app.pending() === 1)
    })
    if (host === 'shared') {
      await t.test('another tab follows to the next core with its subscriptions', async () => {
        const b = await open()
        await lists(b, 'n=xyz')
        const ended = append(b, 'n', '!', { die: 'after', only: first + 2 })
        assert.equal(await ended, 'xyz!')
        for (const page of [a, b]) {
          await lists(page, 'n=xyz!')
          assert.equal(await generation(page), first + 3)
        }
        assert.equal(await append(a, 'n', '?'), 'xyz!?')
        await lists(b, 'n=xyz!?')
      })
    }
    assert.deepEqual(errors, [])
  })
}

test(`a core that holds its lock and stops answering in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const [a, b] = [await open(), await open()]
  await Promise.all([state(a, 'active'), state(b, 'active')])
  const first = await generation(a)
  assert.equal(await append(a, 'n', 'x'), 'x')
  await lists(b, 'n=x')

  // The core reads the note, then holds its thread before the commit.
  const hung = append(a, 'n', 'y', { hang: 5000, only: first })
  await a.waitForTimeout(200)
  await t.test('the tab that returns replaces it, and the command is applied once', async () => {
    await a.evaluate(() => app.setVisible(true))
    assert.equal(await hung, 'xy')
    assert.equal(await generation(a), first + 1)
    await lists(a, 'n=xy')
  })
  await t.test('the old core wakes up and its write is refused', async () => {
    const commits = await eventually(() => a.evaluate(() => app.commits()),
      commits => commits.some(commit => commit.generation === first && !commit.accepted))
    const late = commits.findIndex(commit => !commit.accepted)
    assert.ok(commits.slice(0, late).some(commit => commit.generation === first + 1 && commit.accepted))
    await lists(a, 'n=xy')
  })
  await t.test('the tab it left behind moves to the new core', async () => {
    await b.waitForFunction(next => app.status().generation === next, first + 1)
    await lists(b, 'n=xy')
    assert.equal(await append(b, 'n', 'z'), 'xyz')
    await lists(a, 'n=xyz')
  })
  assert.deepEqual(errors, [])
})

test(`tabs of an old and a new build in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const old = await open('build=1')
  await state(old, 'active')
  const first = await generation(old)
  assert.equal(await append(old, 'n', 'x'), 'x')

  const next = await open('build=2')
  await t.test('the old core hands over and its tab asks for a reload', async () => {
    await Promise.all([state(next, 'active'), state(old, 'outdated')])
    assert.equal(await generation(next), first + 1)
    await lists(next, 'n=x')
    assert.equal(await old.locator('#status').innerText(), 'A newer version is open. Reload this tab.')
    assert.match(await append(old, 'n', 'old'), /^outdated: /)
    assert.equal(await append(next, 'n', 'y'), 'xy')
  })
  await t.test('an old tab opened later does not get the account', async () => {
    // First from the old worker that retired, then from a new worker of the old build.
    const second = await open('build=1')
    await state(second, 'outdated')
    await Promise.all([old.close(), second.close()])
    const third = await open('build=1')
    await state(third, 'outdated')
    assert.equal(await append(next, 'n', 'z'), 'xyz')
    await third.close()
  })
  await t.test('only the core of the latest generation wrote', async () => {
    const commits = await next.evaluate(() => app.commits())
    assert.ok(commits.every(commit => commit.accepted))
    const generations = commits.map(commit => commit.generation)
    assert.deepEqual(generations, [...generations].sort((a, b) => a - b))
    // WebKit starts the new core again when the old tabs close, which advances the generation.
    assert.equal(generations.at(-1), await generation(next))
    assert.ok(generations.at(-1) > first)
  })
  await t.test('with no new tab left, the storage still refuses the old build', async () => {
    await next.close()
    const last = await open('build=1')
    await state(last, 'outdated')
  })
  assert.deepEqual(errors, [])
})

test(`one tab at a time without SharedWorker in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const a = await open('host=dedicated')
  await state(a, 'active')
  const first = await generation(a)
  assert.equal(await append(a, 'n', 'x'), 'x')

  const b = await open('host=dedicated')
  await t.test('the second tab says the app is open elsewhere and refuses edits', async () => {
    await state(b, 'elsewhere')
    assert.deepEqual(await status(b), { state: 'elsewhere', readOnly: false, generation: 0 })
    assert.equal(await b.locator('#status').innerText(), 'Open in another tab')
    assert.match(await append(b, 'n', 'b'), /^elsewhere: /)
    assert.equal(await b.evaluate(() => app.list()), undefined)
  })
  const c = await open('host=dedicated&standby=read')
  await t.test('a tab that chose to read shows the stored notes and follows them', async () => {
    await state(c, 'elsewhere')
    assert.equal((await status(c)).readOnly, true)
    await lists(c, 'n=x')
    assert.equal(await append(a, 'n', 'y'), 'xy')
    await lists(c, 'n=xy')
    assert.match(await append(c, 'n', 'c'), /^elsewhere: /)
  })
  await t.test('when the first tab closes, a waiting tab takes over', async () => {
    await c.close()
    await a.close()
    await state(b, 'active')
    assert.equal(await generation(b), first + 1)
    await lists(b, 'n=xy')
    assert.equal(await append(b, 'n', 'z'), 'xyz')
  })
  assert.deepEqual(errors, [])
})

test(`a tab in the background in ${engine}`, { timeout: 60000 }, async t => {
  const { context, open, errors } = await profile(t)
  const [a, b] = [await open(), await open()]
  await Promise.all([state(a, 'active'), state(b, 'active')])
  await append(a, 'n', 'x')
  for (const page of [a, b]) await lists(page, 'n=x')
  const environment = async () => (await stats(b)).environment

  await t.test('it is sent nothing while hidden and the latest value when shown', async () => {
    await a.evaluate(() => app.setVisible(false))
    const published = await a.evaluate(() => app.published())
    for (const text of ['1', '2', '3']) await append(b, 'n', text)
    await lists(b, 'n=x123')
    await a.waitForTimeout(300)
    assert.equal(await a.evaluate(() => app.published()), published)
    await a.evaluate(() => app.setVisible(true))
    await lists(a, 'n=x123')
    assert.equal(await a.evaluate(() => app.published()), published + 1)
    assert.equal(await append(a, 'n', '4'), 'x1234')
    assert.equal((await status(a)).state, 'active')
  })
  await t.test('the core is in the foreground while any tab is visible', async () => {
    assert.equal((await environment()).foreground, true)
    await a.evaluate(() => app.setVisible(false))
    assert.equal((await environment()).foreground, true)
    await b.evaluate(() => app.setVisible(false))
    assert.equal((await environment()).foreground, false)
    await a.evaluate(() => app.setVisible(true))
    assert.equal((await environment()).foreground, true)
  })
  await t.test('a tab tells the core when the network goes and returns', async () => {
    await context.setOffline(true)
    await eventually(environment, environment => !environment.online)
    await context.setOffline(false)
    await eventually(environment, environment => environment.online)
  })
  assert.deepEqual(errors, [])
})

test(`a core outside any worker in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const page = await open()
  const result = await page.evaluate(async () => (await import('/test/core/inline.ts')).inline())
  assert.deepEqual(result, {
    one: 'x', twice: 'x', again: 'x', refused: 'rejected: refused', late: 'StaleGeneration', after: 'xy',
    seen: [{ id: 'n', text: 'xy' }], generations: [0, 2], old: 'outdated'
  })
  assert.deepEqual(errors, [])
})
