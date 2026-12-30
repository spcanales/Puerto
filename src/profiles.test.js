import { test } from 'node:test'
import assert from 'node:assert/strict'
import { fromElecterm } from './profiles.js'
test('Importa SSH con carpeta, omite duplicados y datos de autenticación', () => {
  const p = {
    _id: '123',
    host: 'example.test',
    username: 'tester',
    port: 2222,
    title: 'Ejemplo',
    password: 'demo',
    privateKey: 'demo',
  }
  const list = fromElecterm(
    {
      bookmarks: [p, p, { type: 'rdp', host: 'other' }],
      bookmarkGroups: [{ title: 'Trabajo', bookmarkIds: ['123'] }],
    },
    [],
  )
  assert.equal(list.length, 1)
  assert.equal(list[0].group, 'Trabajo')
  assert.equal(JSON.stringify(list).includes('demo'), false)
  assert.equal(fromElecterm([p], list).length, 0)
  assert.equal(fromElecterm(p, []).length, 1)
})

import { supply, consume } from './once.js'
test('La contraseña temporal se entrega solo al panel inicial', () => {
  const pane = { id: 1, profile: { host: 'test.invalid' } }
  supply(pane, 'dato sintético')
  assert.equal(JSON.stringify(pane).includes('sintético'), false)
  assert.equal(consume({ ...pane }), null)
  assert.equal(consume(pane), 'dato sintético')
  assert.equal(consume(pane), null)
})
