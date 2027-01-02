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
  // Walk every sequence of events up to a length, remembering whether some core could have applied,
  // and counting the sends here, apart from the count the machine keeps.
  const walk = (op, possible, depth, sends) => {
    if (op.state === 'refused') assert.equal(possible, false, 'refused after a core may have applied it')
    if (op.state === 'refused' || op.state === 'unknown') {
      assert.equal(appliedOf(op), op.state === 'refused' ? false : undefined)
    }
    if (op.state === 'applied') assert.equal(possible, true, 'applied though no core had it')
    // The tab drops a command once its outcome is known, and sends it no more.
    if (!depth || op.state === 'refused' || op.state === 'applied') return
    for (const event of events) {
      // The cores keep their side: none calls a command absent that one applied,
      // and the one core that had it does not say it did nothing. The random
      // schedules check the cores for that.
      if (possible && (event.type === 'absent' || (event.type === 'untouched' && sends === 1))) continue
      if (!possible && event.type === 'result') continue
      let next
      try {
        next = advance(op, event)
      } catch {
        continue
      }
      const sent = event.type === 'sent'
      for (const lands of sent ? [false, true] : [false]) walk(next, possible || lands, depth - 1, sends + sent)
    }
  }
  walk(fresh, false, 6, 0)
  // A command sent again by its opId was sent before, any number of times.
  walk(named, true, 6, Number.POSITIVE_INFINITY)
  walk(named, false, 6, Number.POSITIVE_INFINITY)
})
