import React, { useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import {
  ArrowDownCircle,
  CheckCircle2,
  Download,
  FolderOpen,
  RefreshCw,
} from 'lucide-react'
import { version } from '../package.json'
import { windows } from './platform.js'
import { size } from './transfer.js'

// Owned by App, so a download can finish while Preferences is closed.
export function useUpdates() {
  const [automatic, enable] = useState(
    () => localStorage.puertoAutoUpdate !== 'false',
  )
  const [phase, setPhase] = useState('idle')
  const [available, select] = useState(null)
  const [percent, progress] = useState(0)
  const [error, fail] = useState('')
  const active = useRef(false)

  async function run(next, operation) {
    if (active.current) return
    active.current = true
    fail('')
    setPhase(next)
    try {
      setPhase(await operation())
    } catch (e) {
      fail(String(e))
      setPhase(phase)
    } finally {
      active.current = false
    }
  }
  const check = () =>
    run('checking', async () => {
      const found = await invoke('check_update')
      select(found)
      if (!found) return 'current'
      return found.ready ? 'ready' : 'available'
    })
  useEffect(() => {
    if (automatic) check()
  }, [])

  const download = () =>
    run('downloading', async () => {
      progress(0)
      const channel = new Channel()
      channel.onmessage = progress
      await invoke('download_update', { progress: channel })
      return 'ready'
    })
  const install = () =>
    run('installing', async () =>
      (await invoke('install_update')) ? 'installing' : 'ready',
    )
  const reveal = () =>
    run('ready', async () => {
      await invoke('show_update')
      return 'ready'
    })
  const toggle = (enabled) => {
    localStorage.puertoAutoUpdate = String(enabled)
    enable(enabled)
  }
  return {
    automatic,
    toggle,
    check,
    download,
    install,
    reveal,
    phase,
    available,
    percent,
    error,
  }
}

export function UpdateNotice({ updates, open }) {
  const { phase, available, percent } = updates
  if (!available) return null
  const ready = phase === 'ready'
  return (
    <button
      className="update-notice"
      onClick={open}
      title={'Puerto ' + available.version + ' · Ver actualización'}
    >
      {ready ? <CheckCircle2 /> : <ArrowDownCircle />}
      {phase === 'downloading'
        ? percent + ' %'
        : ready
          ? 'Instalar ' + available.version
          : 'Actualizar a ' + available.version}
    </button>
  )
}

export function UpdatePreferences({ updates }) {
  const {
    automatic,
    toggle,
    check,
    download,
    install,
    reveal,
    phase,
    available,
    percent,
    error,
  } = updates
  const checking = phase === 'checking'
  const downloading = phase === 'downloading'
  const installing = phase === 'installing'
  const ready = phase === 'ready'
  const busy = checking || downloading || installing
  return (
    <section className="updates" aria-label="Actualizaciones">
      <div className="line">
        <h3>Actualizaciones</h3>
        <small>Puerto {version}</small>
        <span className="grow" />
        <button className="border" onClick={check} disabled={busy}>
          <RefreshCw /> {checking ? 'Buscando…' : 'Buscar ahora'}
        </button>
      </div>
      <label className="toggle">
        <input
          type="checkbox"
          checked={automatic}
          onChange={(e) => toggle(e.target.checked)}
        />
        Buscar actualizaciones en GitHub al iniciar Puerto
      </label>
      <div role="status" aria-live="polite">
        {phase === 'current' && !error && (
          <p className="up-to-date">
            <CheckCircle2 /> Tienes la última versión estable.
          </p>
        )}
        {available && !checking && (
          <div className="update-package">
            <strong>
              Puerto {available.version}{' '}
              {installing
                ? '· Instalando…'
                : ready
                  ? '· Descarga verificada'
                  : 'disponible'}
            </strong>
            <small>
              {available.name} · {size(available.size)}
            </small>
            {downloading ? (
              <div className="line">
                <progress
                  aria-label="Descargando actualización"
                  max="100"
                  value={percent}
                />
                {percent} %
              </div>
            ) : (
              !installing && (
                <div className="line">
                  <button
                    className="primary"
                    onClick={ready ? install : download}
                  >
                    {ready ? <RefreshCw /> : <Download />}
                    {ready
                      ? windows
                        ? 'Abrir instalador'
                        : 'Instalar y reiniciar'
                      : 'Descargar'}
                  </button>
                  {ready && (
                    <button onClick={reveal}>
                      <FolderOpen /> Mostrar archivo
                    </button>
                  )}
                </div>
              )
            )}
          </div>
        )}
        {error && <p className="update-error">{error}</p>}
      </div>
    </section>
  )
}
