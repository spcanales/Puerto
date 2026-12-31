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
export function visibleItems(entries, hidden) {
  return entries.filter((e) => !e.link && (hidden || !e.name.startsWith('.')))
}

export function hasActiveEdit(edits, path) {
  return edits.some((e) => e.path === path || e.path.startsWith(path + '/'))
}

export function canPaste(clipboard, dir) {
  if (
    !clipboard?.items.length ||
    !dir?.startsWith('/') ||
    clipboard.source === dir
  )
    return false
  const join = (p, name) => p.replace(/\/$/, '') + '/' + name
  const inside = (path, root) => path === root || path.startsWith(root + '/')
  return clipboard.items.every(
    (f) =>
      !f.link &&
      !inside(dir, join(clipboard.source, f.name)) &&
      !inside(clipboard.source, join(dir, f.name)),
  )
}

export function afterMove(clipboard, source, moved) {
  if (clipboard?.source !== source || !moved?.length) return clipboard
  const names = new Set(moved)
  const items = clipboard.items.filter((f) => !names.has(f.name))
  return items.length ? { ...clipboard, items } : null
}
