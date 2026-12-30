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

// A progress event only repaints its own row, never the remote directory.
export function createTransfer(transferId, upload, dir, name) {
  let state = {
    name,
    count: 0,
    bytes: 0,
    total: 0,
    completed: 0,
    queued: false,
  }
  const listeners = new Set()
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
      state = { ...state, ...value, name: value.name || state.name }
      for (const listener of listeners) listener()
    },
  }
}

export function affectsDirectory(destination, current) {
  return (
    current === destination ||
    current.startsWith(destination.replace(/\/$/, '') + '/')
  )
}
