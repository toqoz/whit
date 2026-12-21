import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

test('Lit in Chromium', { timeout: 30000 }, async t => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
  t.after(() => browser.close())
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  // Load the example and its local modules without a server or network access.
  await page.route('http://whit.test/**', route => {
    const path = new URL(route.request().url()).pathname
    return route.fulfill({ path: fileURLToPath(new URL('..' + path, import.meta.url)) })
  })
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
