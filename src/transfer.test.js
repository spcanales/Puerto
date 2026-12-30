import test from 'node:test'
import assert from 'node:assert/strict'
import { percentage, insidePanel } from './transfer.js'
test('La barra usa bytes y espera la confirmación antes de mostrar 100 %', () => {
  const job = { total: 800, bytes: 200, count: 2, completed: 1 }
  assert.equal(percentage(job), 25)
  assert.equal(percentage({ ...job, bytes: 800 }), 99)
  assert.equal(percentage({ ...job, bytes: 800, completed: 2 }), 100)
  assert.equal(percentage({ ...job, bytes: 0, total: 0 }), 50)
  assert.equal(percentage({ ...job, total: 0, count: 0 }), 0)
})
test('Finder usa coordenadas físicas y solo el panel visible recibe la carpeta', () => {
  const rect = {
    width: 300,
    height: 400,
    left: 500,
    right: 800,
    top: 100,
    bottom: 500,
  }
  assert.equal(insidePanel({ x: 1050, y: 220 }, rect, 2), true)
  assert.equal(insidePanel({ x: 1050, y: 180 }, rect, 2), false)
  assert.equal(insidePanel({ x: 580, y: 190 }, rect, 1), true)
  assert.equal(insidePanel({ x: 580, y: 190 }, { ...rect, width: 0 }, 1), false)
})
