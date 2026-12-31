import test from 'node:test'
import assert from 'node:assert/strict'
import {
  selectFiles,
  visibleItems,
  hasActiveEdit,
  canPaste,
  afterMove,
} from './selection.js'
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
test('Seleccionar todos incluye carpetas visibles y excluye enlaces', () => {
  const files = [
    { name: 'a' },
    { name: '.env' },
    { name: 'dir', dir: true },
    { name: 'link', link: true },
  ]
  assert.deepEqual(visibleItems(files, false), [files[0], files[2]])
  assert.deepEqual(visibleItems(files, true), files.slice(0, 3))
})

test('Una edición protege el archivo y su carpeta, sin afectar a nombres similares', () => {
  const edits = [{ path: '/docs/enero/uno.txt' }]
  for (const path of ['/docs', '/docs/enero', '/docs/enero/uno.txt'])
    assert.equal(hasActiveEdit(edits, path), true)
  for (const path of ['/doc', '/docs/ene', '/docs/enero/dos'])
    assert.equal(hasActiveEdit(edits, path), false)
})

test('El destino no puede coincidir con el origen ni quedar dentro de la selección', () => {
  const clip = {
    source: '/docs',
    items: [{ name: 'a', dir: true }, { name: 'b' }],
  }
  assert.equal(canPaste(clip, '/docs'), false)
  assert.equal(canPaste(clip, '/docs/a'), false)
  assert.equal(canPaste(clip, '/docs/a/sub'), false)
  assert.equal(canPaste(clip, '/docs/ab'), true)
  assert.equal(canPaste(clip, '/'), true)
  assert.equal(
    canPaste({ source: '/', items: [{ name: 'docs' }] }, '/docs'),
    false,
  )
  assert.equal(canPaste({ source: '/a', items: [{ name: 'a' }] }, '/'), false)
  assert.equal(canPaste(null, '/docs'), false)
})
test('Un corte parcial conserva los elementos omitidos y respeta otro origen', () => {
  const clip = {
    source: '/s',
    items: [{ name: 'a' }, { name: 'b' }],
    moving: true,
  }
  assert.equal(afterMove(clip, '/otro', ['a']), clip)
  assert.deepEqual(afterMove(clip, '/s', ['a']).items, [{ name: 'b' }])
  assert.equal(afterMove(clip, '/s', ['a', 'b']), null)
})
