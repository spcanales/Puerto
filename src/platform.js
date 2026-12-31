export const linux = /Linux/.test(globalThis.navigator?.userAgent ?? '')
export const windows = /Windows/.test(globalThis.navigator?.userAgent ?? '')
export const pc = linux || windows
export const shortcut = pc ? 'Ctrl+Shift+' : '⌘'
export const fileKey = pc ? 'Ctrl+' : '⌘'

export function appShortcut(e, onPC = pc) {
  if (!onPC) return e.metaKey ? e.key.toLowerCase() : ''
  // Keep Ctrl+C, Ctrl+D, Ctrl+W, etc. available to the PTY.
  if (!e.ctrlKey || e.altKey || e.metaKey) return ''
  if (['+', '=', '-', '0'].includes(e.key)) return e.key
  if (!e.shiftKey) return ''
  if (/^Digit[1-9]$/.test(e.code)) return e.code.slice(-1)
  return (
    { Comma: ',', BracketLeft: '[', BracketRight: ']' }[e.code] ??
    e.key.toLowerCase()
  )
}
