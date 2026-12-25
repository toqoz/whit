import assert from 'node:assert/strict'
import test from 'node:test'
import { snapshotSource } from '../whit-web.ts'

test('complete snapshots from one instance, including orders above Number.MAX_SAFE_INTEGER', () => {
  const start = 2n ** 60n
  const initial = { order: start, saved: false }
  const { source, accept } = snapshotSource(initial, s => s.order)
  const seen = []
  assert.equal(source.getSnapshot(), initial)
  const off = source.subscribe(() => seen.push(source.getSnapshot()))
  const reply = { order: start + 2n, saved: true }
  accept(reply)
  accept({ ...reply, saved: false })
  accept({ order: start + 1n, saved: false })
  assert.deepEqual(seen, [reply])
  assert.equal(source.getSnapshot(), reply)
  off()
  accept({ order: start + 3n, saved: false })
  assert.equal(source.getSnapshot().saved, false)
  assert.equal(seen.length, 1)
})

test('two views may register the same callback and detach independently', () => {
  const { source, accept } = snapshotSource(0n, v => v)
  let calls = 0
  const changed = () => calls++
  const a = source.subscribe(changed)
  const b = source.subscribe(changed)
  accept(1n)
  a()
  a()
  accept(2n)
  b()
  accept(3n)
  assert.equal(calls, 3)
})

test('a listener that throws does not stop the others or reach the owner', () => {
  const { source, accept } = snapshotSource(0n, v => v)
  const uncaught = []
  const caught = error => uncaught.push(error.message)
  process.setUncaughtExceptionCaptureCallback(caught)
  const seen = []
  source.subscribe(() => { throw new Error('view failed') })
  source.subscribe(() => seen.push(source.getSnapshot()))
  accept(1n)
  accept(2n)
  assert.deepEqual(seen, [1n, 2n])
  return new Promise(resolve => setImmediate(() => {
    process.setUncaughtExceptionCaptureCallback(null)
    assert.deepEqual(uncaught, ['view failed', 'view failed'])
    resolve()
  }))
})

test('reentrant replies wake the reader again with only the latest value', () => {
  const { source, accept } = snapshotSource(0n, v => v)
  const seen = []
  source.subscribe(() => {
    const value = source.getSnapshot()
    if (value === 2n) {
      accept(3n)
      accept(4n)
      accept(3n)
    }
    seen.push(value)
  })
  accept(2n)
  assert.deepEqual(seen, [2n, 4n])
})
