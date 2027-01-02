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

    // Edits sent at the same moment are all applied, in some order.
    const texts = await Promise.all([append(b, 'n4', '1'), append(c, 'n4', '2'), append(b, 'n4', '3')])
    assert.deepEqual(texts.map(text => text.length).sort(), [1, 2, 3])
    const final = texts.find(text => text.length === 3)
    assert.deepEqual([...final].sort(), ['1', '2', '3'])
    for (const page of [b, c]) await lists(page, `n1=xy+ n2=z!? n3=c n4=${final}`)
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

    /** The rows each commit wrote to a note and to the outbox, by generation. */
    const writes = async id => (await a.evaluate(() => app.commits())).flatMap(commit => {
      const rows = commit.rows.filter(row => row[0] !== 'whit.ops' && row[1] === id).map(row => row[0])
      return rows.length ? [`${commit.generation}${commit.accepted ? '' : ' refused'}: ${rows.sort().join('+')}`] : []
    })
    await t.test('after the commit and before the reply, the command sent again is not applied twice', async () => {
      // A note nothing has touched: its text and its outbox row must both come from this one commit.
      assert.equal(await append(a, 'after', 'y', { die: 'after', only: first }), 'y')
      assert.equal(await generation(a), first + 1)
      await lists(a, 'after=y n=x')
      await a.waitForFunction(() => app.pending() === 2)
      assert.deepEqual(await writes('after'), [`${first}: notes+outbox`])
    })
    await t.test('before the commit, nothing is stored until the next core applies it once', async () => {
      assert.equal(await append(a, 'before', 'z', { die: 'before', only: first + 1 }), 'z')
      assert.equal(await generation(a), first + 2)
      await lists(a, 'after=y before=z n=x')
      await a.waitForFunction(() => app.pending() === 3)
      assert.deepEqual(await writes('before'), [`${first + 2}: notes+outbox`])
    })
    if (host === 'shared') {
      await t.test('another tab follows to the next core with its subscriptions', async () => {
        const b = await open()
        await lists(b, 'after=y before=z n=x')
        assert.equal(await append(b, 'n', '!', { die: 'after', only: first + 2 }), 'x!')
        for (const page of [a, b]) {
          await lists(page, 'after=y before=z n=x!')
          assert.equal(await generation(page), first + 3)
        }
        assert.equal(await append(a, 'n', '?'), 'x!?')
        await lists(b, 'after=y before=z n=x!?')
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
  const d = await open('host=dedicated&early=n:early')
  await t.test('a command sent before the tab knew is refused, not kept for later', async () => {
    await state(d, 'elsewhere')
    assert.equal(await d.evaluate(() => app.early()), 'elsewhere: applied=false')
  })
  await t.test('when the first tab closes, a waiting tab takes over', async () => {
    await Promise.all([c.close(), d.close()])
    await a.close()
    await state(b, 'active')
    assert.equal(await generation(b), first + 1)
    await lists(b, 'n=xy')
    assert.equal(await append(b, 'n', 'z'), 'xyz')
  })
  await t.test('when only the holder\'s worker ends, its tab must send the command again itself', async () => {
    const held = await generation(b)
    const e = await open('host=dedicated')
    await state(e, 'elsewhere')
    // Only the worker of that generation ends, just before it commits.
    const lost = b.evaluate(held => app.send('own', 'k', undefined, { die: 'before', only: held }), held)
    await state(e, 'active')
    // The tab whose worker ended is second now. Nothing moves its command to the new holder.
    assert.match(await lost, /^elsewhere: applied=undefined opId=\d+\.\d+$/)
    const opId = (await b.evaluate(() => app.unknown())).at(-1)
    await state(b, 'elsewhere')
    assert.equal(await e.evaluate(() => app.stored('own')), undefined)
    // Any tab that kept the input and the opId can send it again, and it is applied once.
    assert.equal(await e.evaluate(opId => app.send('own', 'k', opId), opId), 'k')
    await e.close()
    await state(b, 'active')
    assert.equal(await b.evaluate(opId => app.send('own', 'k', opId), opId), 'k')
    assert.equal(await b.evaluate(() => app.stored('own')), 'k')
  })
  await t.test('a holder that answered and then stopped is replaced by the tab that returns', async () => {
    const e = await open('host=dedicated')
    await state(e, 'elsewhere')
    const held = await generation(b)
    const hung = append(b, 'n', '!', { hang: 4000, only: held })
    await e.waitForTimeout(200)
    await e.evaluate(() => app.setVisible(true))
    await state(e, 'active')
    assert.equal(await generation(e), held + 1)
    // The tab of the core that stopped cannot tell whether its command was applied.
    assert.equal(await hung, 'elsewhere: the core that had this command is gone')
    await state(b, 'elsewhere')
    await lists(e, 'n=xyz own=k')
    assert.equal(await append(e, 'n', '?'), 'xyz?')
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
    one: 'x', refused: 'rejected: refused', late: 'StaleGeneration', after: 'xy',
    seen: [{ id: 'n', text: 'xy' }], generations: [0, 2], old: 'outdated'
  })
  assert.deepEqual(errors, [])
})

/** Run one case of test/core/cases.ts in a page, where the cores share the page's thread. */
async function inPage(t, name, ...args) {
  const { open, errors } = await profile(t)
  const page = await open()
  const result = await page.evaluate(async ([name, args]) =>
    (await import('/test/core/cases.ts'))[name](...args), [name, args])
  assert.deepEqual(errors, [])
  return result
}

test(`the account and its generation in ${engine}`, { timeout: 60000 }, async t => {
  for (const at of ['generation', 'open']) {
    await t.test(`a core robbed while it waits in ${at}() never advances the generation`, async () => {
      assert.deepEqual(await inPage(t, 'stolenWhileOpening', at), {
        state: 'active', first: 'x', second: 'xy', same: true, stored: true, stops: ['core-1 superseded']
      })
    })
  }
  await t.test('the holder does not retire on the claim of a core that was robbed', async () => {
    assert.deepEqual(await inPage(t, 'staleClaim'), { text: 'x', same: true, stops: 0 })
  })
  await t.test('an old claim that arrives late does not answer for a holder that stopped', async () => {
    assert.deepEqual(await inPage(t, 'lateClaim'), { before: 'elsewhere', claims: true, after: 'active' })
  })
  for (const order of [[1, 2], [2, 1]]) {
    await t.test(`builds ${order.join(' then ')} wait together and the newer one gets the account`, async () => {
      assert.deepEqual(await inPage(t, 'bothWaiting', order), ['active', 'outdated'])
    })
  }
})

test(`what a tab hears about its commands in ${engine}`, { timeout: 120000 }, async t => {
  const unknown = reason => ({ reason, applied: 'undefined' })
  const refused = { reason: 'rejected', applied: 'false' }
  await t.test('a command applied before a lost reply is not called unapplied when the storage then fails', async () => {
    assert.deepEqual(await inPage(t, 'resentIntoFailure'), {
      first: unknown('rejected'), stored: 'x', again: 'x', after: 'x'
    })
  })
  await t.test('a command whose outcome is unknown stays unknown for a tab that is second', async () => {
    assert.deepEqual(await inPage(t, 'unknownStaysUnknown'), {
      first: unknown('elsewhere'), again: unknown('elsewhere'), there: 'X', stored: 'X'
    })
  })
  await t.test('a reply the core cannot post still settles the promise, and the command is applied once', async () => {
    assert.deepEqual(await inPage(t, 'replyCannotBePosted'), {
      first: unknown('timeout'), again: 'B', stored: 'B', state: 'active', cannotSay: true
    })
  })
  await t.test('a refusal holds for a later copy of the command that crosses it', async () => {
    assert.deepEqual(await inPage(t, 'refusalCrossesResend'), { sent: refused, stored: null })
  })
  for (const failing of [false, true]) {
    const when = failing ? ', while the storage fails' : ''
    await t.test(`another tab asks by opId, and no tab makes the core apply the command again${when}`, async () => {
      assert.deepEqual(await inPage(t, 'retriedByAnotherTab', failing), {
        lost: unknown('timeout'), other: 'X', own: 'X', next: 'XY', late: unknown('timeout'), stored: 'XY'
      })
    })
  }
  await t.test('a sender\'s numbers decide: the same pair is the same command for every tab', async () => {
    assert.deepEqual(await inPage(t, 'senderNumbers'), {
      seen: [
        'result 2 ok b', 'result 1 applied=false', 'result 2 ok b', 'result 2 ok b',
        'result 2 applied=null', 'result 3 ok bc', 'result 1 applied=untouched'
      ],
      other: ['result 3 ok bc', 'result 3 ok bc'],
      stored: 'bc'
    })
  })
  await t.test('a sender idle for less than the retention is kept', async () => {
    assert.deepEqual(await inPage(t, 'clocks', 'short of the retention'), {
      lost: unknown('timeout'), again: 'X', next: 'XY', stored: 'XY'
    })
  })
  for (const move of ['past the retention', 'past it and back']) {
    await t.test(`a clock moved ${move} retires the sender, and its command is not applied again`, async () => {
      assert.deepEqual(await inPage(t, 'clocks', move), {
        lost: unknown('timeout'), again: unknown('rejected'), next: 'XY', stored: 'XY'
      })
    })
  }
  await t.test('refusals that all arrive late still settle the promise', async () => {
    assert.deepEqual(await inPage(t, 'lateRefusals'), refused)
  })
  await t.test('a check of the model that throws refuses the command', async () => {
    assert.deepEqual(await inPage(t, 'checkThrows'), refused)
  })
  await t.test('a rejection names the command to ask about again, and no other name is taken', async () => {
    assert.deepEqual(await inPage(t, 'opIdOnError'), {
      applied: 'undefined', named: true, again: 'x', foreign: 'TypeError', stored: 'x'
    })
  })
  await t.test('a command due to be sent again does not spin a timer while the tab has no core', async () => {
    assert.deepEqual(await inPage(t, 'idleTimers'), { sent: unknown('timeout'), few: true })
  })
  await t.test('the model cannot read or write the tables of the core, also when it hides that it tried', async () => {
    assert.deepEqual(await inPage(t, 'reservedTables'), {
      once: 'X', declared: refused, loudly: refused, quietly: refused, after: 'XY', stored: 'XY',
      listed: 'nothing', peeked: 'nothing'
    })
  })
  await t.test('a command ends at its deadline or when it is cancelled, after asking more and more slowly', async () => {
    assert.deepEqual(await inPage(t, 'deadlines'), {
      unanswered: { reason: 'timeout', applied: 'false', opId: 'undefined' },
      lost: unknown('timeout'), again: 'x', stored: 'x',
      already: { reason: 'cancelled', applied: 'false' }, cancelled: { reason: 'cancelled', applied: 'false' },
      commands: 6, inquiries: true, slower: true
    })
  })
  await t.test('a command the model refused was not applied', async () => {
    assert.deepEqual(await inPage(t, 'refusedByModel'), refused)
  })
  await t.test('a command sent from a status listener follows the ones already waiting', async () => {
    assert.deepEqual(await inPage(t, 'orderAtWelcome'), { a: 'A', b: 'AB', stored: 'AB' })
  })
  await t.test('a tab shown while it connects is sent changes', async () => {
    assert.deepEqual(await inPage(t, 'shownWhileConnecting'), {
      foreground: true, list: [{ id: 'n', text: 'x' }]
    })
  })
})

test(`limits at the boundary in ${engine}`, { timeout: 60000 }, async t => {
  await t.test('the core answers only well-formed messages', async () => {
    assert.deepEqual(await inPage(t, 'malformed'), {
      seen: [
        // Number 1 twice: once with a bad `settled`, once without a command.
        'welcome', 'result 1 applied=untouched', 'result 1 applied=untouched', 'result 2 applied=untouched',
        'result 3 applied=untouched', 'result 4 applied=untouched', 'result 5 ok x', 'pong'
      ],
      stored: 'x'
    })
  })
  await t.test('the core keeps a bounded number of commands waiting for one tab', async () => {
    assert.deepEqual(await inPage(t, 'corePending'), {
      early: ['result 3 applied=untouched'],
      seen: ['result 3 applied=untouched', 'result 1 ok a', 'result 2 ok ab'], stored: 'ab'
    })
  })
  await t.test('a tab refuses what it cannot send and leaves no promise waiting', async () => {
    const refused = { reason: 'rejected', applied: 'false' }
    assert.deepEqual(await inPage(t, 'tabLimits'), {
      refused: [refused, refused, refused, refused], third: refused,
      subscribed: ['subscribed', 'subscribed', 'RangeError'], query: 'RangeError', stored: 'ab'
    })
  })
  await t.test('a limit must be a whole number above zero', async () => {
    const all = Array(6).fill('RangeError')
    assert.deepEqual(await inPage(t, 'badLimits'), { tab: all, core: all })
  })
  await t.test('a time must be a whole number of milliseconds above zero, for the tab and the core alike', async () => {
    const all = Array(6).fill('RangeError')
    assert.deepEqual(await inPage(t, 'badTimeouts'), { timeout: all, deadline: all, holderTimeout: all, retention: all })
  })
})

// WHIT_RACE_SEEDS=2000 tries more schedules. WHIT_RACE_FIRST picks where they start.
test(`cores started, robbed, replaced and ended in a random order in ${engine}`, { timeout: 600000 }, async t => {
  const { open, errors } = await profile(t)
  const page = await open()
  const first = Number(process.env.WHIT_RACE_FIRST ?? 1)
  const count = Number(process.env.WHIT_RACE_SEEDS ?? 120)
  const failed = await page.evaluate(async ([first, count]) =>
    (await import('/test/core/race.ts')).races(first, count), [first, count])
  assert.deepEqual(failed.map(({ seed, violations }) => ({ seed, violations })), [])
  assert.deepEqual(errors, [])
})

test(`a command without a reply, sent again after every tab closed in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const old = await open('build=1')
  await state(old, 'active')
  await old.evaluate(() => { app.faults.dropResults = true })
  const lost = old.evaluate(() => app.send('n', 'X'))
  await eventually(() => old.evaluate(() => app.stored('n')), stored => stored === 'X')
  const next = await open('build=2')
  await Promise.all([state(next, 'active'), state(old, 'outdated')])
  assert.match(await lost, /^outdated: applied=undefined opId=\d+\.\d+$/)
  // The app keeps the command's name with its input, as it would in a draft.
  const opId = (await old.evaluate(() => app.unknown())).at(-1)
  await Promise.all([old.close(), next.close()])
  const last = await open('build=3')
  await state(last, 'active')
  // The tabs that could have had the reply are gone. The record of the command is not.
  assert.equal(await last.evaluate(opId => app.send('n', 'X', opId), opId), 'X')
  await lists(last, 'n=X')
  assert.deepEqual(errors, [])
})

function random(seed) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

/**
 * The random schedule again, with real tabs and workers and the test disk in
 * IndexedDB. See test/core/race.ts for the rules it checks.
 */
async function workerRace(t, seed) {
  const { open } = await profile(t)
  const next = random(seed)
  const pick = items => items[Math.floor(next() * items.length)]
  const dedicated = seed % 4 === 3
  // Some schedules let a tab have only a few commands waiting.
  const query = `${dedicated ? 'host=dedicated&' : ''}${next() < 0.4 ? 'pending=4&' : ''}deadline=1500&retention=60000&`
  const log = []
  const seats = []
  const commands = []
  let builds = 1
  const state = seat => seat.page.evaluate(() => app.status().state).catch(() => 'closed')
  const seat = async build => {
    const created = { page: await open(`${query}build=${build}`), build, open: true }
    // What a tab says it has can arrive late, after other tabs sent the same commands again.
    await created.page.evaluate(() => { app.faults.settledDelay = 300 })
    seats.push(created)
    log.push(`open a tab of build ${build}`)
    return created
  }
  const send = (seat, command) => {
    command.waiting++
    log.push(`send ${command.token}${command.opId ? ` again as ${command.opId}` : ''}`)
    seat.page.evaluate(([token, opId, refuse, poke]) =>
      app.send('n', token, opId ?? undefined, { refuse, ...(poke ? { poke } : {}) }),
    [command.token, command.opId, command.refuse, command.poke])
      // The tab closed with the command waiting.
      .catch(() => 'closed: applied=undefined')
      .then(outcome => {
        if (outcome.includes('applied=false')) command.refused = true
        else if (!outcome.includes('applied=')) command.applied = true
        // A rejection that cannot say names the command, for any tab to ask again.
        command.opId ??= /applied=undefined opId=(\S+)$/.exec(outcome)?.[1]
        log.push(`${command.token}: ${outcome}`)
        command.waiting--
      })
  }
  await seat(1)
  for (let step = 0; step < 30; step++) {
    const roll = next()
    const opened = seats.filter(seat => seat.open)
    const active = []
    for (const seat of opened) if (await state(seat) === 'active') active.push(seat)
    const on = (seat, work, arg) => seat.page.evaluate(work, arg).catch(() => {})
    if (roll < 0.1 && opened.length < 4) {
      if (next() < 0.25) builds++
      await seat(next() < 0.7 ? builds : Math.max(1, builds - 1))
    } else if (roll < 0.16 && opened.length > 1) {
      const closing = pick(opened)
      closing.open = false
      log.push('close a tab')
      await closing.page.close()
    } else if (roll < 0.21) {
      log.push('lose the next reply')
      await on(pick(opened), () => { app.faults.dropNext++ })
    } else if (roll < 0.25) {
      log.push('the next replies are slow')
      await on(pick(opened), () => { app.faults.slowNext += 3 })
    } else if (roll < 0.33) {
      const fault = pick([{ writes: 1 }, { posts: 1 }, { die: true }])
      // One tab's own worker ends and no other, where each tab has its own.
      if (fault.die && dedicated) {
        log.push('end one worker')
        await on(pick(opened), () => app.terminate())
      } else {
        log.push(`fault ${JSON.stringify(fault)}`)
        await on(pick(opened), fault => app.fault(fault), fault)
      }
    } else if (roll < 0.35) {
      // The cores' clock: past the time a sender is kept, back again, a little, or far.
      const by = pick([60001, -60001, 20000, -20000, 600000])
      log.push(`the clock moves by ${by}`)
      await on(pick(opened), by => app.fault({ clock: by }), by)
    } else if (roll < 0.4) {
      log.push('an old claim arrives')
      await on(pick(opened), index => { if (app.claims()) app.replay(index) }, Math.floor(next() * 100))
    } else if (roll < 0.58) {
      // Ask about a command again by its opId from any tab: while another asks too,
      // after another has the answer, after its sender was retired, and from a tab
      // that waits for the account or has no core.
      const named = commands.filter(command => command.opId)
      if (opened.length && named.length) send(pick(opened), pick(named))
    } else if (opened.length) {
      // Now and then a command that tries to drop what the core knows of a sender.
      const poke = next() < 0.08 ? pick(['openly', 'undeclared', 'quietly']) : undefined
      const command = {
        token: `<${commands.length}>`, refuse: !poke && next() < 0.15, poke, waiting: 0, applied: false, refused: false
      }
      commands.push(command)
      send(pick(opened), command)
    }
    await new Promise(resolve => setTimeout(resolve, Math.floor(next() * 120)))
  }

  // The faults stop. End with a tab of the newest build and wait for everything to settle.
  for (const { page } of seats.filter(seat => seat.open)) {
    await page.evaluate(() => {
      app.faults.dropNext = app.faults.slowNext = 0
      app.fault({ clear: true })
    }).catch(() => {})
  }
  const newest = Math.max(...seats.map(seat => seat.build))
  if (!seats.some(seat => seat.open && seat.build === newest)) await seat(newest)
  // With dedicated workers one of the newest tabs holds the account and the others wait.
  const newestSeats = seats.filter(seat => seat.open && seat.build === newest)
  let last = newestSeats[0]
  const violations = []
  try {
    await eventually(async () => {
      for (const seat of newestSeats) if (await state(seat) === 'active') last = seat
      return [await state(last), commands.filter(command => command.waiting).length]
    }, ([state, waiting]) => state === 'active' && !waiting)
  } catch {
    for (const command of commands.filter(command => command.waiting)) {
      violations.push(`a promise for ${command.token} never settled`)
    }
    if (await state(last) !== 'active') violations.push(`no tab of the newest build is active`)
  }
  if (!violations.length) {
    const end = await last.page.evaluate(() => app.send('n', '<end>'))
    if (!end.endsWith('<end>')) violations.push(`the last write: ${end}`)
  }
  const text = await last.page.evaluate(() => app.stored('n')) ?? ''
  for (const { token, refuse, poke, applied, refused } of commands) {
    const times = text.split(token).length - 1
    if (refuse && times) violations.push(`${token} is stored though the model refuses it`)
    if (poke && times) violations.push(`${token} is stored though it meddled with the core's tables`)
    // Whatever the clock did, and whoever asked again.
    if (times > 1) violations.push(`${token} was applied ${times} times`)
    if (applied && times !== 1) violations.push(`${token} resolved and is stored ${times} times`)
    if (refused && times !== 0) violations.push(`${token} was called not applied and is stored ${times} times`)
  }
  // One core writes at a time: the generations only rise, and each has one writer.
  const commits = (await last.page.evaluate(() => app.commits())).filter(commit => commit.accepted)
  const writers = new Map()
  let latest = 0
  for (const { generation, writer } of commits) {
    if (generation < latest) violations.push(`generation ${generation} wrote after ${latest}`)
    latest = generation
    if (writers.get(generation) !== undefined && writers.get(generation) !== writer) {
      violations.push(`generation ${generation} has two writers`)
    }
    writers.set(generation, writer)
  }
  return violations.length ? { seed, violations, log } : undefined
}

// WHIT_WORKER_SEEDS=60 tries more schedules. WHIT_WORKER_FIRST picks where they start.
test(`tabs and workers opened, closed, ended and failed in a random order in ${engine}`, { timeout: 1800000 }, async t => {
  const first = Number(process.env.WHIT_WORKER_FIRST ?? 1)
  const count = Number(process.env.WHIT_WORKER_SEEDS ?? 6)
  const failed = []
  for (let seed = first; seed < first + count; seed++) {
    await t.test(`schedule ${seed}`, async t => {
      const broken = await workerRace(t, seed)
      if (broken) failed.push(broken)
      assert.equal(broken, undefined)
    })
  }
})

test(`the test page and a save whose outcome is unknown in ${engine}`, { timeout: 60000 }, async t => {
  const { open, errors } = await profile(t)
  const page = await open('timeout=150&deadline=450')
  await state(page, 'active')
  await page.evaluate(() => { app.faults.dropResults = true })
  await page.getByLabel('Text').fill('X')
  await page.getByRole('button', { name: 'Append' }).click()
  await t.test('it does not claim that nothing was saved, and keeps the input', async () => {
    const alert = page.getByRole('alert')
    await alert.filter({ hasText: /./ }).waitFor()
    assert.match(await alert.innerText(), /^It is not known whether this was saved/)
    assert.equal(await page.getByLabel('Text').inputValue(), 'X')
    await lists(page, 'a=X')
  })
  await t.test('Append again sends the same command, which is not applied twice', async () => {
    await page.evaluate(() => { app.faults.dropResults = false })
    await page.getByRole('button', { name: 'Append' }).click()
    await page.waitForFunction(() => document.querySelector('[role=alert]').textContent === '')
    assert.equal(await page.getByLabel('Text').inputValue(), '')
    await lists(page, 'a=X')
    assert.equal(await page.evaluate(() => app.stored('a')), 'X')
  })
  await t.test('Append pressed again while the first save waits does not save the text twice', async () => {
    await page.evaluate(() => { app.faults.dropResults = true })
    await page.getByLabel('Text').fill('Y')
    const button = page.getByRole('button', { name: 'Append' })
    await button.click()
    // The page does not take a second press while it waits. Submitting the form past the button must not either.
    assert.equal(await button.isDisabled(), true)
    await page.evaluate(() => document.querySelector('form').requestSubmit())
    await page.getByRole('alert').filter({ hasText: /not known/ }).waitFor()
    await page.evaluate(() => { app.faults.dropResults = false })
    await button.click()
    await page.waitForFunction(() => document.querySelector('[role=alert]').textContent === '')
    await lists(page, 'a=XY')
    assert.equal(await page.evaluate(() => app.stored('a')), 'XY')
  })
  assert.deepEqual(errors, [])
})
