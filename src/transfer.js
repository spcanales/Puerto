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
