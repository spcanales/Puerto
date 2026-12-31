import { linux } from './platform.js'
import parseBookmarkImport from './electerm/parse-bookmark-import.js'
export const empty = {
  id: '',
  name: '',
  user: '',
  host: '',
  port: null,
  key: '',
  group: '',
  tunnel: null,
}
export const address = (p) =>
  p
    ? (p.user ? p.user + '@' : '') + p.host + (p.port ? ':' + p.port : '')
    : linux
      ? 'Este equipo'
      : 'Este Mac'
export function fromElecterm(json, profiles) {
  const { bookmarks, bookmarkGroups } = parseBookmarkImport(json)
  const known = new Set(profiles.map(address))
  const items = []
  for (const b of bookmarks) {
    if (
      (b.type && b.type !== 'ssh') ||
      typeof b.host !== 'string' ||
      !/^[a-zA-Z0-9_.:][\w.:-]*$/.test(b.host)
    )
      continue
    const group = bookmarkGroups.find((g) => g.bookmarkIds?.includes(b.id))
    const item = {
      ...empty,
      host: b.host,
      user: String(b.username || ''),
      name: String(b.title || b.host),
      group: String(group?.title || 'Electerm'),
      port: b.port ? Number(b.port) : null,
    }
    if (
      known.has(address(item)) ||
      !/^([\w.][\w.-]*)?$/.test(item.user) ||
      (item.port !== null &&
        !(Number.isInteger(item.port) && item.port > 0 && item.port <= 65535))
    )
      continue
    items.push(item)
    known.add(address(item))
  }
  return items
}
