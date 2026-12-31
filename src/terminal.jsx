import { pc, windows, appShortcut } from './platform.js'
import { consume } from './once'
import React, { useEffect, useRef } from 'react'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import { SearchAddon } from '@xterm/addon-search'
import { Channel, invoke } from '@tauri-apps/api/core'
import { defaultTheme, defaultThemeLight } from './electerm/theme-defaults'
import '@xterm/xterm/css/xterm.css'
export const themes = {
  Puerto: {
    ...defaultTheme().themeConfig,
    background: '#0e141e',
    foreground: '#e1e9f4',
    cursor: '#60e5ce',
    selectionBackground: '#304967',
    black: '#101620',
    blue: '#7eabff',
    cyan: '#65deeb',
    green: '#6fe0b5',
    magenta: '#c59dff',
    yellow: '#ffd885',
  },
  Electerm: defaultTheme().themeConfig,
  Cobre: defaultThemeLight().themeConfig,
  Papel: {
    ...defaultTheme().themeConfig,
    background: '#f7f6f1',
    foreground: '#283854',
    cursor: '#01796e',
    selectionBackground: '#c6dedf',
    blue: '#2a5eb5',
    green: '#058567',
    cyan: '#146d89',
    magenta: '#8532a4',
    yellow: '#935303',
    white: '#53617a',
  },
}
export const live = new Map()
export function Shell({
  pane,
  selected,
  shown,
  font,
  theme,
  onExit,
  onFocus,
  onSize,
  notify,
}) {
  const el = useRef()
  const { id, profile } = pane
  useEffect(() => {
    const t = new Terminal({
      fontFamily: '"SF Mono",Menlo,monospace',
      fontSize: font,
      lineHeight: 1.24,
      theme: themes[theme],
      cursorBlink: true,
      cursorStyle: 'block',
      scrollback: 15000,
      macOptionIsMeta: false,
      minimumContrastRatio: 4.5,
      allowProposedApi: false,
    })
    const fit = new FitAddon(),
      search = new SearchAddon()
    t.loadAddon(fit)
    t.loadAddon(search)
    t.open(el.current)
    let gone = false,
      ready = false
    const layout = () => {
      if (
        !gone &&
        el.current?.clientWidth > 30 &&
        el.current?.clientHeight > 30
      )
        fit.fit()
    }
    live.set(id, { t, layout, search })
    layout()
    if (selected) t.focus()
    const ro = new ResizeObserver(layout)
    ro.observe(el.current)
    const dimensions = () => {
      onSize(id, t.cols + ' × ' + t.rows)
      if (ready)
        invoke('resize', { id, rows: t.rows, cols: t.cols }).catch(notify)
    }
    t.onResize(dimensions)
    t.attachCustomKeyEventHandler((e) => {
      if (!pc) return !e.metaKey
      if (e.defaultPrevented) return false
      const key = appShortcut(e)
      if (key !== 'c' && key !== 'v') return true
      if (e.type === 'keydown') {
        e.preventDefault()
        if (key === 'c') {
          if (t.hasSelection())
            (windows
              ? navigator.clipboard.writeText(t.getSelection())
              : invoke('terminal_clipboard', { text: t.getSelection() })
            ).catch(notify)
        } else {
          ;(windows
            ? navigator.clipboard.readText()
            : invoke('terminal_clipboard', { text: null })
          )
            .then((text) => {
              if (!gone && ready && text) t.paste(text)
            })
            .catch(notify)
        }
      }
      return false
    })
    const output = new Channel()
    output.onmessage = (chunk) => {
      if (gone) return
      if (chunk.startsWith('!')) {
        ready = false
        onExit(id, Number(chunk.slice(1)))
        return
      }
      t.write(Uint8Array.from(atob(chunk), (v) => v.charCodeAt(0)))
    }
    t.onData((data) => {
      if (ready) invoke('input', { id, data }).catch(notify)
    })
    invoke('start', {
      id,
      profile,
      once: consume(pane),
      cols: t.cols,
      rows: t.rows,
      output,
    })
      .then(() => {
        if (gone) return invoke('stop', { id })
        ready = true
        dimensions()
      })
      .catch((e) => {
        if (!gone) {
          notify(e)
          onExit(id, 1)
        }
      })
    return () => {
      gone = true
      ro.disconnect()
      live.delete(id)
      if (ready) invoke('stop', { id })
      t.dispose()
    }
  }, [id])
  useEffect(() => {
    const item = live.get(id)
    item.t.options.theme = themes[theme]
    item.t.options.fontSize = font
    if (shown) {
      item.layout()
      if (selected && !document.querySelector('.shade, .find')) item.t.focus()
    }
  }, [shown, selected, font, theme])
  return <div className="xhost" onMouseDown={onFocus} ref={el} />
}
