import assert from 'node:assert/strict'
import test from 'node:test'
import { advance, appliedOf, fresh, named } from '../whit-core-op.ts'

const events = [
  { type: 'sent' }, { type: 'result', value: 1 }, { type: 'absent' }, { type: 'untouched' }, { type: 'abandoned' }
]
const sentOnce = advance(fresh, { type: 'sent' })
const sentTwice = advance(sentOnce, { type: 'sent' })

test('every step of a command, from every state', () => {
  const unknown = sends => ({ state: 'unknown', sends })
  const refused = { state: 'refused' }
  const applied = { state: 'applied', value: 1 }
  const table = [
    [fresh, [unknown(1), Error, Error, Error, refused]],
    [sentOnce, [unknown(2), applied, refused, refused, unknown(1)]],
    [sentTwice, [unknown(3), applied, refused, unknown(2), unknown(2)]],
    [named, [unknown(Infinity), applied, refused, unknown(Infinity), unknown(Infinity)]],
    [applied, [applied, applied, applied, applied, applied]],
    [refused, [refused, refused, refused, refused, refused]]
  ]
  for (const [from, expected] of table) {
    events.forEach((event, i) => {
      const where = `${JSON.stringify(from)} on ${event.type}`
      if (expected[i] === Error) assert.throws(() => advance(from, event), where)
      else assert.deepEqual(advance(from, event), expected[i], where)
    })
  }
})

test('no path reports "not applied" for a command a core may have applied', () => {
  // Walk every sequence of events up to a length, remembering whether some core could have applied.
  const walk = (op, possible, depth) => {
    if (op.state === 'refused') assert.equal(possible, false, 'refused after a core may have applied it')
    if (op.state === 'refused' || op.state === 'unknown') {
      assert.equal(appliedOf(op), op.state === 'refused' ? false : undefined)
    }
    // The tab drops a command once its outcome is known, and sends it no more.
    if (!depth || op.state === 'refused' || op.state === 'applied') return
    for (const event of events) {
      // A core cannot say it found nothing, or did nothing, about a command it applied.
      if (possible && (event.type === 'absent' || (event.type === 'untouched' && op.sends === 1))) continue
      if (!possible && event.type === 'result') continue
      let next
      try {
        next = advance(op, event)
      } catch {
        continue
      }
      for (const lands of event.type === 'sent' ? [false, true] : [false]) walk(next, possible || lands, depth - 1)
    }
  }
  walk(fresh, false, 6)
  walk(named, true, 6)
  walk(named, false, 6)
})
