import test from 'node:test'
import assert from 'node:assert/strict'
import {
  percentage,
  formatRemaining,
  measuring,
  size,
  insidePanel,
  createTransfer,
  affectsDirectory,
} from './transfer.js'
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

test('Cada transferencia mantiene su ruta y solo actualiza su propio progreso', () => {
  const a = createTransfer('a', true, '/docs', 'informe')
  const b = createTransfer('b', false, '/otra', 'informe')
  let renders = 0
  const unsubscribe = a.subscribe(() => renders++)
  a.update({ count: 1, bytes: 35, total: 100, name: '' })
  b.update({ queued: true })
  b.update({ count: 1, bytes: 80, total: 100, queued: false })
  assert.equal(renders, 1)
  assert.equal(a.snapshot().name, 'informe')
  assert.equal(percentage(a.snapshot()), 35)
  assert.equal(percentage(b.snapshot()), 80)
  unsubscribe()
  a.update({ completed: 1 })
  assert.equal(renders, 1)
  assert.equal(b.dir, '/otra')
  assert.equal(percentage(b.snapshot()), 80)
})
test('Una subida solo refresca el destino visible o sus subcarpetas', () => {
  assert.ok(affectsDirectory('/datos', '/datos'))
  assert.ok(affectsDirectory('/datos', '/datos/2026'))
  assert.ok(affectsDirectory('/', '/otra'))
  assert.equal(affectsDirectory('/datos', '/datos-viejos'), false)
  assert.equal(affectsDirectory('/datos', '/otra'), false)
})

test('Las subidas y descargas simultáneas miden su velocidad por separado', () => {
  let now = 0
  const mib = 1024 * 1024
  const up = createTransfer('u', true, '/a', 'a', () => now)
  const down = createTransfer('d', false, '/b', 'b', () => now)
  for (const job of [up, down]) job.update({ total: 100 * mib, count: 1 })
  now = 500
  up.update({ bytes: 2 * mib })
  down.update({ bytes: mib / 4 })
  up.tick()
  down.tick()
  assert.equal(size(up.snapshot().rate), '4.0 MB')
  assert.equal(size(down.snapshot().rate), '512.0 KB')
  assert.equal(up.snapshot().remaining, 25)
  assert.equal(down.snapshot().remaining, 200)
  assert.equal(formatRemaining(down.snapshot().remaining), '3 min 20 s')
})

test('La espera y la pausa no cuentan en el promedio al reanudar', () => {
  let now = 0
  const job = createTransfer('1', true, '/', 'test', () => now)
  job.update({ queued: true, total: 5000, count: 2 })
  now = 30000
  job.tick()
  assert.equal(job.snapshot().rate, null)
  job.update({ queued: false })
  now += 1000
  job.update({ bytes: 1000 })
  job.tick()
  assert.equal(job.snapshot().rate, 1000)
  job.update({ paused: true })
  now += 60000
  job.update({ bytes: 1200 })
  job.tick()
  assert.equal(job.snapshot().rate, null)
  assert.equal(job.snapshot().remaining, null)
  job.update({ paused: false })
  assert.equal(job.snapshot().rate, null)
  now += 1000
  job.update({ bytes: 1400 })
  job.tick()
  assert.equal(job.snapshot().rate, 200)
  assert.equal(job.snapshot().remaining, 18)
})

test('La media móvil conserva el lote, descarta muestras antiguas y detecta una conexión sin avance', () => {
  let now = 0
  const job = createTransfer('2', false, '/datos', 'uno', () => now)
  job.update({ total: 10000, count: 2 })
  for (let i = 1; i <= 6; i++) {
    now += 1000
    job.update({
      bytes: 1000 + 100 * i,
      completed: i > 1 ? 1 : 0,
      name: i > 1 ? 'dos' : 'uno',
    })
    job.tick()
    if (i === 2) assert.equal(job.snapshot().rate, 600)
  }
  assert.equal(job.snapshot().rate, 100)
  assert.equal(job.snapshot().remaining, 84)
  for (let i = 0; i < 5; i++) {
    now += 1000
    job.tick()
  }
  assert.equal(job.snapshot().rate, 0)
  assert.equal(job.snapshot().remaining, null)
  job.update({ bytes: 2100 })
  now += 1000
  job.tick()
  assert.equal(job.snapshot().rate, 100)
  job.update({ bytes: 10000 })
  assert.equal(job.snapshot().remaining, null)
  assert.equal(percentage(job.snapshot()), 99)
  job.update({ completed: 2 })
  assert.equal(measuring(job.snapshot()), false)
})
test('Preparación, archivos vacíos y errores no producen estimaciones', () => {
  let now = 0
  const job = createTransfer('3', true, '/', 'a', () => now)
  for (const update of [
    {},
    { count: 1, total: 0 },
    { count: 2, total: 100, failure: 'Error' },
  ]) {
    job.update(update)
    now += 5000
    job.tick()
    assert.equal(job.snapshot().rate, null)
    assert.equal(job.snapshot().remaining, null)
  }
})
test('El tiempo restante usa duraciones breves y legibles en español', () => {
  assert.equal(formatRemaining(null), '—')
  assert.equal(formatRemaining(Infinity), '—')
  assert.equal(formatRemaining(0.3), '1 s')
  assert.equal(formatRemaining(60), '1 min')
  assert.equal(formatRemaining(61), '1 min 1 s')
  assert.equal(formatRemaining(3840), '1 h 4 min')
  assert.equal(formatRemaining(90000), '1 d 1 h')
})

test('Esperar una decisión no altera la velocidad y omitir descuenta los bytes', () => {
  let now = 0
  const job = createTransfer('x', false, '/', 'doc', () => now)
  job.update({ count: 3, total: 300 })
  now += 1000
  job.update({ bytes: 100, completed: 1 })
  job.tick()
  assert.equal(job.snapshot().rate, 100)
  job.update({ conflict: { token: 't' } })
  now += 60000
  job.tick()
  assert.equal(job.snapshot().rate, null)
  assert.equal(measuring(job.snapshot()), false)
  job.update({ conflict: null, total: 200, completed: 2 })
  assert.equal(percentage(job.snapshot()), 50)
  now += 1000
  job.update({ bytes: 150 })
  job.tick()
  assert.equal(job.snapshot().rate, 50)
  assert.equal(job.snapshot().remaining, 1)
})
