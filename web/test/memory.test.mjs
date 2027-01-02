import assert from 'node:assert/strict'
import test from 'node:test'
import { memoryDisk, storageOn } from '../whit-core-memory.ts'

const signal = new AbortController().signal

test('a commit stores every row or none', async () => {
  const disk = memoryDisk()
  const generation = await disk.open(1, 0, signal)
  await disk.commit(generation, [['notes', 'kept', 'before']])
  // The last row cannot be copied. IndexedDB would abort the transaction here.
  await assert.rejects(disk.commit(generation, [
    ['notes', 'n', 'X'], ['notes', 'kept'], ['outbox', 'n', { f: () => 1 }]
  ]))
  assert.deepEqual(await disk.read([{ table: 'notes' }, { table: 'outbox' }]), [['notes', 'kept', 'before']])
})

test('what a transaction read or wrote cannot be changed behind it', async () => {
  const storage = storageOn(memoryDisk())
  const generation = await storage.open(1, await storage.generation(), signal)
  await storage.write(generation, [{ table: 'notes' }], tx => {
    tx.put('notes', 'a', { text: 'one' })
    tx.get('notes', 'a').text = 'changed after put'
    tx.all('notes')[0][1].text = 'changed through all'
  })
  assert.deepEqual(await storage.read([{ table: 'notes' }], rows => rows.all('notes')), [['a', { text: 'one' }]])
})

test('a transaction whose callback throws stores nothing', async () => {
  const storage = storageOn(memoryDisk())
  const generation = await storage.open(1, await storage.generation(), signal)
  await assert.rejects(storage.write(generation, [{ table: 'notes' }], tx => {
    tx.put('notes', 'a', 'one')
    throw new Error('refused')
  }))
  assert.deepEqual(await storage.read([{ table: 'notes' }], rows => rows.all('notes')), [])
})
