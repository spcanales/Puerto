export function selectFiles(
  names,
  selected,
  anchor,
  name,
  { range, add } = {},
) {
  const start = names.indexOf(anchor),
    end = names.indexOf(name)
  if (end === -1) return selected
  const next = new Set(add ? selected : [])
  if (range && start !== -1) {
    for (const item of names.slice(
      Math.min(start, end),
      Math.max(start, end) + 1,
    ))
      next.add(item)
  } else if (next.has(name)) next.delete(name)
  else next.add(name)
  return next
}
export function visibleFiles(entries, hidden) {
  return entries.filter(
    (e) => !e.dir && !e.link && (hidden || !e.name.startsWith('.')),
  )
}
