export const linux = /Linux/.test(globalThis.navigator?.userAgent ?? '')
export const shortcut = linux ? 'Ctrl+Shift+' : '⌘'
export const fileKey = linux ? 'Ctrl+' : '⌘'

export function appShortcut(e, onLinux = linux) {
  if (!onLinux) return e.metaKey ? e.key.toLowerCase() : ''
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
