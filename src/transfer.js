export function percentage({ bytes, total, completed, count }) {
  if (!count) return 0
  if (completed === count) return 100
  return Math.min(
    99,
    Math.floor(100 * (total ? bytes / total : completed / count)),
  )
}
export function insidePanel(position, rect, scale) {
  if (!position || !rect?.width || !rect.height) return false
  const x = position.x / scale,
    y = position.y / scale
  return x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

export const size = (n) =>
  n < 1024
    ? n + ' B'
    : n < 1048576
      ? (n / 1024).toFixed(1) + ' KB'
      : n < 1073741824
        ? (n / 1048576).toFixed(1) + ' MB'
        : (n / 1073741824).toFixed(2) + ' GB'

const windowMs = 5000
export function measuring(info) {
  return (
    info.count > 0 &&
    info.completed < info.count &&
    info.total > info.bytes &&
    !info.paused &&
    !info.conflict &&
    !info.queued &&
    !info.failure
  )
}

export function formatRemaining(seconds) {
  if (seconds == null || !Number.isFinite(seconds)) return '—'
  const s = Math.max(0, Math.ceil(seconds))
  if (s < 60) return s + ' s'
  const parts = (count, unit, remainder, subunit) =>
    count + ' ' + unit + (remainder ? ' ' + remainder + ' ' + subunit : '')
  const minutes = Math.floor(s / 60)
  if (minutes < 60) return parts(minutes, 'min', s % 60, 's')
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return parts(hours, 'h', minutes % 60, 'min')
  return parts(Math.floor(hours / 24), 'd', hours % 24, 'h')
}

// A progress event only repaints its own row, never the remote directory.
export function createTransfer(
  transferId,
  upload,
  dir,
  name,
  now = () => performance.now(),
) {
  let state = {
    name,
    count: 0,
    bytes: 0,
    total: 0,
    completed: 0,
    queued: false,
    paused: false,
    rate: null,
    remaining: null,
  }
  const listeners = new Set()
  const samples = []
  function publish(next) {
    state = next
    for (const listener of listeners) listener()
  }
  return {
    transferId,
    upload,
    dir,
    snapshot: () => state,
    subscribe(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    update(value) {
      const next = { ...state, ...value, name: value.name || state.name }
      // Keep the same history across files in a batch, but not across pauses.
      if (
        !measuring(next) ||
        !measuring(state) ||
        next.bytes < state.bytes ||
        next.total !== state.total
      ) {
        samples.length = 0
        next.rate = null
        next.remaining = null
        if (measuring(next)) samples.push({ at: now(), bytes: next.bytes })
      }
      publish(next)
    },
    // Sample even without progress messages so a stalled channel falls to 0 B/s.
    tick() {
      if (!measuring(state)) return
      const at = now()
      const { bytes, total } = state
      if (at <= samples[samples.length - 1].at) return
      samples.push({ at, bytes })
      while (samples.length > 2 && samples[1].at <= at - windowMs)
        samples.shift()
      const elapsed = at - samples[0].at
      const delta = bytes - samples[0].bytes
      if (!delta && elapsed < windowMs && state.rate == null) return
      const rate = (delta * 1000) / elapsed
      const remaining = rate > 0 ? Math.ceil((total - bytes) / rate) : null
      if (rate !== state.rate || remaining !== state.remaining)
        publish({ ...state, rate, remaining })
    },
  }
}

export function affectsDirectory(destination, current) {
  return (
    current === destination ||
    current.startsWith(destination.replace(/\/$/, '') + '/')
  )
}
