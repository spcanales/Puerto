import test from 'node:test'
import assert from 'node:assert/strict'
import { selectFiles, visibleFiles } from './selection.js'
test('Selección continua, discontinua y en orden inverso', () => {
  const list = ['a', 'b', 'c', 'd']
  let sel = selectFiles(list, new Set(), null, 'd')
  sel = selectFiles(list, sel, 'd', 'b', { range: true })
  assert.deepEqual([...sel], ['b', 'c', 'd'])
  sel = selectFiles(list, sel, 'd', 'c', { add: true })
  assert.deepEqual([...sel], ['b', 'd'])
  sel = selectFiles(list, sel, 'd', 'a', { add: true })
  assert.deepEqual([...sel], ['b', 'd', 'a'])
  assert.deepEqual([...selectFiles(list, sel, 'a', 'b')], ['b'])
})
test('Seleccionar todos no incluye carpetas, enlaces ni archivos ocultos sin mostrar', () => {
  const files = [
    { name: 'a' },
    { name: '.env' },
    { name: 'dir', dir: true },
    { name: 'link', link: true },
  ]
  assert.deepEqual(visibleFiles(files, false), files.slice(0, 1))
  assert.deepEqual(visibleFiles(files, true), files.slice(0, 2))
})
