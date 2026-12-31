import { test } from 'node:test'
import assert from 'node:assert/strict'
import { appShortcut } from './platform.js'
test('Linux y Windows reservan las teclas de control para la terminal', () => {
  for (const key of 'cdwtnbfkvl') {
    assert.equal(appShortcut({ key, ctrlKey: true }, true), '')
    assert.equal(
      appShortcut(
        { key: key.toUpperCase(), ctrlKey: true, shiftKey: true },
        true,
      ),
      key,
    )
    assert.equal(appShortcut({ key, metaKey: true }, false), key)
  }
  assert.equal(
    appShortcut(
      { key: '<', code: 'Comma', ctrlKey: true, shiftKey: true },
      true,
    ),
    ',',
  )
  assert.equal(appShortcut({ key: '+', ctrlKey: true }, true), '+')
})
