import assert from 'node:assert/strict'
import test from 'node:test'
import {
  LIMITS, PROTOCOL, duration, jsonSize, readCoreMessage, readPeerMessage, readTabMessage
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
  const command = { type: 'command', opId: id, attempt: 1, command: { append: { id: 'n', text: 'x' } } }
  for (const message of [
    hello, command,
    { type: 'subscribe', id: 1, query: { list: '' } }, { type: 'unsubscribe', id: 1 },
    { type: 'settled', opIds: [id] }, { type: 'visible', visible: false }, { type: 'online', online: true },
    { type: 'ping', id: 0 },
    // Another protocol is let through for the core to refuse by its number.
    { type: 'hello', protocol: PROTOCOL + 1 }
  ]) assert.ok(tab(message), JSON.stringify(message))
  for (const message of [
    null, 'hello', [], {}, { type: 'other' },
    { ...hello, tab: 5 }, { ...hello, visible: 'yes' }, { ...hello, account: '' }, { ...hello, protocol: Number.NaN },
    { ...hello, protocol: '1' }, { type: 'hello', protocol: Number.POSITIVE_INFINITY },
    { ...command, opId: '' }, { ...command, opId: 7 }, { type: 'command', opId: id, attempt: 1 },
    { ...command, attempt: undefined }, { ...command, attempt: 1.5 },
    { ...command, command: { append: { id: 'n', text: Number.NaN } } },
    { ...command, command: undefined }, { ...command, command: 'x'.repeat(LIMITS.json) },
    { type: 'subscribe', id: 1 }, { type: 'subscribe', id: 1.5, query: {} }, { type: 'subscribe', id: -1, query: {} },
    { type: 'subscribe', id: 1, query: { at: Number.NaN } },
    { type: 'settled', opIds: 'all' }, { type: 'settled', opIds: [1] },
    { type: 'settled', opIds: Array(LIMITS.settled + 1).fill(id) },
    { type: 'visible', visible: 1 }, { type: 'online' }, { type: 'ping', id: Number.NaN }, { type: 'ping', id: '1' }
  ]) assert.ok(!tab(message), JSON.stringify(message))
})

test('a core message has every field, and a value that is JSON within the limit', () => {
  const snapshot = { type: 'snapshot', id: 1, generation: 1, sequence: 1, value: [] }
  const result = { type: 'result', opId: id, attempt: 1, ok: true, value: null }
  const failed = { type: 'result', opId: id, attempt: 1, ok: false, error: 'no', applied: null }
  for (const message of [
    snapshot, result, failed, { ...failed, applied: false }, { ...failed, applied: 'untouched' },
    { type: 'welcome', instance: id, generation: 1 },
    { type: 'standby', instance: id, silent: false, readable: true },
    { type: 'standby', instance: id, silent: false, readable: true, address: 'whit:a' },
    { type: 'retired', reason: 'outdated' }, { type: 'pong', id: 1 }
  ]) assert.ok(core(message), JSON.stringify(message))
  const { value: _, ...bare } = snapshot
  for (const message of [
    null, {}, { type: 'other' },
    bare, { type: 'result', opId: id, attempt: 1, ok: true }, { ...result, attempt: undefined },
    { ...snapshot, value: 'x'.repeat(LIMITS.value) }, { ...result, value: 'x'.repeat(LIMITS.value) },
    { ...snapshot, value: Number.NaN }, { ...result, value: { f: undefined } },
    { ...snapshot, sequence: 1.5 }, { ...snapshot, generation: Number.POSITIVE_INFINITY },
    { ...failed, applied: true }, { ...failed, applied: undefined }, { ...failed, error: 5 },
    { ...result, ok: 'yes' },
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

test('a duration is a finite number above zero', () => {
  assert.equal(duration('timeout', 10), 10)
  for (const value of ['10', true, null, undefined, Number.NaN, 0, -1, Number.POSITIVE_INFINITY, 2 ** 31, [10]]) {
    assert.throws(() => duration('timeout', value), RangeError, String(value))
  }
})
