import assert from 'node:assert/strict'
import test from 'node:test'
import {
  LIMITS, PROTOCOL, duration, jsonSize, limitsWith, opIdOf, parseOpId, readCoreMessage, readPeerMessage, readTabMessage
} from '../whit-core-protocol.ts'

const tab = data => readTabMessage(data, LIMITS) !== undefined
const core = data => readCoreMessage(data, LIMITS) !== undefined
const peer = data => readPeerMessage(data) !== undefined
const id = 'b0a1c6a2-1111-4222-8333-444455556666'

test('a JSON value is null, a boolean, a finite number, a string, or arrays and plain objects of those', () => {
  for (const value of [null, true, 0, -1.5, '', 'text', [], [1, [2]], {}, { a: { b: [null] } }]) {
    assert.notEqual(jsonSize(value, 1000), undefined, JSON.stringify(value))
  }
  const cyclic = {}
  cyclic.self = cyclic
  for (const value of [
    undefined, Number.NaN, Number.POSITIVE_INFINITY, 1n, () => {}, Symbol('s'), new Date(0), new Map(),
    [undefined], { a: Number.NaN }, { a: undefined }, cyclic, Object.create({ inherited: 1 })
  ]) assert.equal(jsonSize(value, 1000), undefined, String(value))
})

test('a limit is a whole number above zero', () => {
  assert.deepEqual(limitsWith(), LIMITS)
  assert.equal(limitsWith({ settled: 1 }).settled, 1)
  for (const value of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, '8', null, 2 ** 60]) {
    for (const name of Object.keys(LIMITS)) assert.throws(() => limitsWith({ [name]: value }), RangeError, `${name} ${value}`)
  }
})

test('the size of a JSON value is the length of its text, and stops at the limit', () => {
  for (const value of [null, true, 12.5, 'a"b', [1, 'two', null], { a: 1, 'b c': [true] }]) {
    assert.equal(jsonSize(value, 1000), JSON.stringify(value).length)
  }
  assert.equal(jsonSize('x'.repeat(10), 12), 12)
  assert.equal(jsonSize('x'.repeat(10), 11), undefined)
  let deep = []
  for (let i = 0; i < 1000; i++) deep = [deep]
  assert.equal(jsonSize(deep, 1e6), undefined)
})

test('a tab message has every field, of its type and within the limits', () => {
  const hello = { type: 'hello', protocol: PROTOCOL, account: 'a', tab: id, visible: true, online: true }
  const command = { type: 'command', sender: 3, seq: 1, command: { append: { id: 'n', text: 'x' } } }
  for (const message of [
    hello, command, { ...command, settled: 0 }, { type: 'register' },
    { type: 'subscribe', id: 1, query: { list: '' } }, { type: 'unsubscribe', id: 1 },
    { type: 'settled', sender: 3, seq: 0 }, { type: 'inquire', sender: 3, seq: 1 },
    { type: 'visible', visible: false }, { type: 'online', online: true }, { type: 'ping', id: 0 },
    // Another protocol is let through for the core to refuse by its number.
    { type: 'hello', protocol: PROTOCOL + 1 }
  ]) assert.ok(tab(message), JSON.stringify(message))
  for (const message of [
    null, 'hello', [], {}, { type: 'other' },
    { ...hello, tab: 5 }, { ...hello, visible: 'yes' }, { ...hello, account: '' }, { ...hello, protocol: Number.NaN },
    { ...hello, protocol: '1' }, { type: 'hello', protocol: Number.POSITIVE_INFINITY },
    { ...command, sender: 0 }, { ...command, sender: '3' }, { ...command, seq: 0 }, { ...command, seq: 1.5 },
    { ...command, seq: Number.NaN }, { ...command, settled: -1 }, { ...command, settled: 0.5 },
    { type: 'command', sender: 3, seq: 1 },
    { ...command, command: { append: { id: 'n', text: Number.NaN } } },
    { ...command, command: undefined }, { ...command, command: 'x'.repeat(LIMITS.json) },
    { type: 'subscribe', id: 1 }, { type: 'subscribe', id: 1.5, query: {} }, { type: 'subscribe', id: -1, query: {} },
    { type: 'subscribe', id: 1, query: { at: Number.NaN } },
    { type: 'settled', sender: 3 }, { type: 'settled', sender: 3, seq: '1' }, { type: 'inquire', sender: 3 },
    { type: 'visible', visible: 1 }, { type: 'online' }, { type: 'ping', id: Number.NaN }, { type: 'ping', id: '1' }
  ]) assert.ok(!tab(message), JSON.stringify(message))
})

test('a core message has every field, and a value that is JSON within the limit', () => {
  const snapshot = { type: 'snapshot', id: 1, generation: 1, sequence: 1, value: [] }
  const result = { type: 'result', sender: 3, seq: 1, ok: true, value: null }
  const failed = { type: 'result', sender: 3, seq: 1, ok: false, error: 'no', applied: null }
  for (const message of [
    snapshot, result, failed, { ...failed, applied: false }, { ...failed, applied: 'untouched' },
    { ...failed, gone: true }, { type: 'sender', sender: 1 },
    { type: 'welcome', instance: id, generation: 1 },
    { type: 'standby', instance: id, silent: false, readable: true },
    { type: 'standby', instance: id, silent: false, readable: true, address: 'whit:a' },
    { type: 'retired', reason: 'outdated' }, { type: 'pong', id: 1 }
  ]) assert.ok(core(message), JSON.stringify(message))
  const { value: _, ...bare } = snapshot
  for (const message of [
    null, {}, { type: 'other' },
    bare, { type: 'result', sender: 3, seq: 1, ok: true },
    { ...snapshot, value: 'x'.repeat(LIMITS.value) }, { ...result, value: 'x'.repeat(LIMITS.value) },
    { ...snapshot, value: Number.NaN }, { ...result, value: { f: undefined } },
    { ...snapshot, sequence: 1.5 }, { ...snapshot, generation: Number.POSITIVE_INFINITY },
    { ...failed, applied: true }, { ...failed, applied: undefined }, { ...failed, error: 5 }, { ...failed, gone: 1 },
    { ...result, ok: 'yes' }, { ...result, sender: 0 }, { ...result, seq: '1' },
    { type: 'sender', sender: 0 }, { type: 'sender' },
    { type: 'welcome', instance: id, generation: '1' }, { type: 'welcome', generation: 1 },
    { type: 'standby', instance: id, silent: 0, readable: true },
    { type: 'retired', reason: 'bored' }, { type: 'pong', id: null }
  ]) assert.ok(!core(message), JSON.stringify(message))
})

test('a message between cores has every field', () => {
  for (const message of [
    { type: 'arrive', instance: id, build: 1, probe: 3 },
    { type: 'held', instance: id, build: 1 },
    { type: 'held', instance: id, build: 1, address: 'whit:a', to: id, probe: 3 },
    { type: 'changed', instance: id, tables: ['notes'] }
  ]) assert.ok(peer(message), JSON.stringify(message))
  for (const message of [
    null, { type: 'arrive', instance: id, build: 1 }, { type: 'arrive', instance: id, build: Number.NaN, probe: 1 },
    { type: 'arrive', build: 1, probe: 1 }, { type: 'held', instance: id, build: '1' },
    { type: 'held', instance: id, build: 1, to: id }, { type: 'held', instance: id, build: 1, probe: 1.5, to: id },
    { type: 'changed', instance: id, tables: [1] }, { type: 'changed', instance: id }
  ]) assert.ok(!peer(message), JSON.stringify(message))
})

test('a duration is a whole number of milliseconds above zero', () => {
  assert.equal(duration('timeout', 10), 10)
  for (const value of ['10', true, null, undefined, Number.NaN, 0, -1, 400.5, Number.POSITIVE_INFINITY, 2 ** 31, [10]]) {
    assert.throws(() => duration('timeout', value), RangeError, String(value))
  }
})

test('an opId names a sender and one of its commands', () => {
  assert.equal(opIdOf(12, 3), '12.3')
  assert.deepEqual(parseOpId('12.3'), { sender: 12, seq: 3 })
  for (const value of ['', '12', '12.', '.3', '0.3', '12.0', '1.2.3', '-1.2', '1e3.1', ' 1.2', 'k', 12.3, null, undefined]) {
    assert.equal(parseOpId(value), undefined, String(value))
  }
})

test('sizes are UTF-8 bytes of the JSON text', () => {
  const bytes = value => new TextEncoder().encode(JSON.stringify(value)).length
  for (const value of [
    'ascii', '漢字', 'é', '😀', 'a"b\\c\n\u0001', '\ud83d', { '漢': ['😀', 'é'] }, ['\u2028', '\u007f']
  ]) assert.equal(jsonSize(value, 1e6), bytes(value), JSON.stringify(value))
  // 400,000 characters, and 1,200,002 bytes.
  assert.equal(jsonSize('漢'.repeat(400_000), LIMITS.json), undefined)
  assert.equal(jsonSize('漢'.repeat(349_524), LIMITS.json), 1_048_574)
  assert.equal(jsonSize('漢'.repeat(349_525), LIMITS.json), undefined)
  assert.ok(!tab({ type: 'command', sender: 1, seq: 1, command: '漢'.repeat(400_000) }))
})

test('the text of an error is bounded', () => {
  const failed = { type: 'result', sender: 1, seq: 1, ok: false, applied: null, error: 'x'.repeat(5000) }
  assert.ok(!core(failed))
  assert.ok(core({ ...failed, error: 'x'.repeat(1024) }))
})
