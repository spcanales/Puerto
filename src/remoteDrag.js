import { useEffect, useRef, useState } from 'react'
import { canPaste } from './selection'

// Pointer events keep remote moves separate from Tauri's native Finder drops.
export function useRemoteDrag(box, source, enabled, paste) {
  const [drag, setDrag] = useState(null)
  const held = useRef(null)
  const suppress = useRef(false)
  function cancel() {
    held.current = null
    setDrag(null)
  }
  useEffect(() => {
    cancel()
    if (!enabled) return
    const escape = (e) => {
      if (e.key === 'Escape' && held.current?.moving) {
        e.preventDefault()
        e.stopPropagation()
        cancel()
      }
    }
    window.addEventListener('blur', cancel)
    window.addEventListener('keydown', escape, true)
    return () => {
      window.removeEventListener('blur', cancel)
      window.removeEventListener('keydown', escape, true)
      held.current = null
    }
  }, [enabled, source])
  function hit(e, clip) {
    const target = document
      .elementFromPoint(e.clientX, e.clientY)
      ?.closest('[data-drop-dir]')
    const dir = target?.dataset.dropDir
    return target && box.current?.contains(target) && canPaste(clip, dir)
      ? dir
      : null
  }
  function start(e, items) {
    if (!enabled || e.button !== 0 || e.ctrlKey || !e.isPrimary) return
    const button = e.currentTarget
    button.setPointerCapture(e.pointerId)
    held.current = {
      x: e.clientX,
      y: e.clientY,
      id: e.pointerId,
      clip: { source, items, moving: true },
    }
  }
  const events = {
    onPointerDownCapture() {
      suppress.current = false
    },
    onPointerMove(e) {
      const h = held.current
      if (!h || e.pointerId !== h.id) return
      if (!h.moving && Math.hypot(e.clientX - h.x, e.clientY - h.y) < 6) return
      h.moving = true
      suppress.current = true
      e.preventDefault()
      const list = box.current.querySelector('.listing')
      const rect = list.getBoundingClientRect()
      if (
        e.clientX >= rect.left &&
        e.clientX <= rect.right &&
        e.clientY >= rect.top &&
        e.clientY <= rect.bottom
      ) {
        if (e.clientY < rect.top + 22) list.scrollTop -= 14
        if (e.clientY > rect.bottom - 22) list.scrollTop += 14
      }
      setDrag({
        x: Math.min(e.clientX + 14, window.innerWidth - 195),
        y: Math.min(e.clientY + 16, window.innerHeight - 45),
        count: h.clip.items.length,
        dir: hit(e, h.clip),
      })
    },
    onPointerUp(e) {
      const h = held.current
      if (!h || e.pointerId !== h.id) return
      cancel()
      if (!h.moving || !enabled || h.clip.source !== source) return
      const dir = hit(e, h.clip)
      if (dir) paste(h.clip, dir)
    },
    onLostPointerCapture: cancel,
    onPointerCancel: cancel,
    onClickCapture(e) {
      if (!suppress.current || e.detail === 0) return
      e.stopPropagation()
      e.preventDefault()
      suppress.current = false
    },
  }
  return { start, events, drag }
}
