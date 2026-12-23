import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

/** Open a page on local files, without a server or network access. */
async function open(t) {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
  t.after(() => browser.close())
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.route('http://whit.test/**', route => {
    const path = new URL(route.request().url()).pathname
    return route.fulfill({ path: fileURLToPath(new URL('..' + path, import.meta.url)) })
  })
  return { page, errors }
}

test('Lit and Solid views of one Rust product', { timeout: 30000 }, async t => {
  const { page, errors } = await open(t)
  await page.goto('http://whit.test/example/index.html')
  const [lit, solid] = [page.locator('#lit'), page.locator('#solid')]
  const click = (view, name) => view.getByRole('button', { name }).click()
  // The Lit view keeps its text in a shadow root.
  const text = view => view.evaluate(el =>
    (el.querySelector('product-view')?.shadowRoot ?? el).textContent)
  await click(solid, 'Details')
  assert.equal(await solid.locator('output').innerText(), 'Total: $3.00')
  assert.equal(await lit.locator('output').count(), 0)
  await click(solid, 'Add')
  await click(lit, 'Add')
  await click(lit, 'Details')
  for (const view of [lit, solid]) {
    assert.match(await text(view), /Tea × 3/)
    assert.equal(await view.locator('output').innerText(), 'Total: $9.00')
  }
  await click(solid, 'Details')
  assert.equal(await solid.locator('output').count(), 0)
  assert.equal(await lit.locator('output').count(), 1)
  assert.deepEqual(errors, [])
})

test('Lit in Chromium', { timeout: 30000 }, async t => {
  const { page, errors } = await open(t)
  await page.goto('http://whit.test/example/index.html')
  await t.test('Rust quantity and a local disclosure update together', async () => {
    const product = page.locator('product-view')
    const click = name => product.getByRole('button', { name }).click()
    await click('Details')
    assert.equal(await product.locator('output').innerText(), 'Total: $3.00')
    await click('Add')
    assert.equal(await product.locator('output').innerText(), 'Total: $6.00')
    await click('Details')
    await click('Remove')
    assert.equal(await product.locator('output').count(), 0)
    await click('Details')
    assert.equal(await product.locator('output').innerText(), 'Total: $3.00')
  })
  const run = (name, arg) => page.evaluate(async ([name, arg]) => {
    const cases = await import('../dist/test/controller.js')
    return cases[name](arg)
  }, [name, arg])
  await t.test('reconnect, ignore old callbacks, switch source and batch notifications', async () => {
    assert.deepEqual(await run('reconnect'), {
      initial: '1', detached: 0, resumed: '3', renders: 2, final: '5', counts: [0, 1], total: 4
    })
  })
  await t.test('a synchronous initial notification refreshes willUpdate derivations', async () => {
    assert.deepEqual(await run('initialNotification'), ['2', 4])
  })
  await t.test('an invalidation after the read schedules another render', async () => {
    assert.equal(await run('duringRender'), '2')
  })
  await t.test('reconnection while subscribing leaves one live subscription', async () => {
    assert.deepEqual(await run('duringSubscription'), ['3', 1, 0])
  })
  await t.test('release can remove the host or change its source again', async () => {
    assert.deepEqual((await run('duringRelease', true)).counts, [0, 0, 0])
    assert.deepEqual(await run('duringRelease', false), { value: '4', counts: [0, 0, 1] })
  })
  assert.deepEqual(errors, [])
})

test('Solid in Chromium', { timeout: 30000 }, async t => {
  const { page, errors } = await open(t)
  // The development build reports misuse of the graph on the console.
  page.on('console', message => errors.push(message.text()))
  const imports = {
    'solid-js': '/node_modules/solid-js/dist/solid.dev.js',
    '@solidjs/signals': '/node_modules/@solidjs/signals/dist/dev.js'
  }
  await page.route('http://whit.test/solid', route => route.fulfill({
    contentType: 'text/html',
    body: `<!doctype html><script type="importmap">${JSON.stringify({ imports })}</script>`
  }))
  await page.goto('http://whit.test/solid')
  const run = name => page.evaluate(async name => {
    const cases = await import('/dist/test/solid.js')
    return cases[name]()
  }, name)
  await t.test('keep a reselected source, switch, batch notifications and dispose', async () => {
    assert.deepEqual(await run('switching'), {
      seen: [1, 3, 2, 5], kept: true, counts: [0, 1], disposed: 0
    })
  })
  await t.test('a publication runs only its readers, and a memo stops equal results', async () => {
    assert.deepEqual(await run('precision'), { component: 1, value: 3, parity: 1, local: 1 })
  })
  await t.test('the first read includes a notification sent while subscribing', async () => {
    assert.deepEqual(await run('duringSubscription'), { seen: [2], listeners: 0 })
  })
  await t.test('a publication during a read runs the reader again', async () => {
    assert.equal(await run('duringRead'), 2)
  })
  await t.test('a handler reads its own change from the source before Solid flushes', async () => {
    assert.deepEqual(await run('inHandler'), { before: [1, 2], after: 2 })
  })
  assert.deepEqual(errors, [])
})
