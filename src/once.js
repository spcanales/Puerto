// The key is the newly opened pane, never a profile in the sidebar.
const waiting = new WeakMap()
export function supply(pane, password) {
  if (password) waiting.set(pane, password)
}
export function consume(pane) {
  const value = waiting.get(pane) ?? null
  waiting.delete(pane)
  return value
}
