import React, { useState, useEffect, useRef } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { confirm } from '@tauri-apps/plugin-dialog'
import {
  ArrowUp,
  Folder,
  FolderOpen,
  File,
  Upload,
  Download,
  RefreshCw,
  X,
  KeyRound,
  Eye,
  EyeOff,
  ArrowRight,
  Trash2,
  Network,
  Check,
} from 'lucide-react'
import { themes } from './terminal'
export function Icon({ title, children, ...props }) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      className="icon"
      {...props}
    >
      {children}
    </button>
  )
}
export function Modal({ title, close, children }) {
  return (
    <div
      className="shade"
      onMouseDown={(e) => e.target === e.currentTarget && close()}
    >
      <section className="modal" role="dialog" aria-label={title}>
        <header>
          <h2>{title}</h2>
          <Icon title="Cerrar" onClick={close}>
            <X />
          </Icon>
        </header>
        {children}
      </section>
    </div>
  )
}
export function Editor({ initial, close, connect, refresh, groups }) {
  const [p, set] = useState(initial),
    [error, fail] = useState('')
  const secret = useRef(null)
  const [typed, mark] = useState(false)
  const [remember, rememberIt] = useState(true)
  const [reveal, show] = useState(false)
  const [busy, saving] = useState(false)
  const changed =
    initial.saved &&
    (p.user.trim() !== initial.user ||
      p.host.trim() !== initial.host ||
      p.port !== initial.port)
  const stored = initial.saved && !changed
  const clearStored = initial.saved && (!remember || changed)
  const update = (key, value) => set((old) => ({ ...old, [key]: value }))
  const field = (key, label, placeholder, extra = {}) => (
    <label>
      {label}
      <input
        value={p[key] ?? ''}
        placeholder={placeholder}
        onChange={(e) =>
          update(
            key,
            key === 'port' ? Number(e.target.value) || null : e.target.value,
          )
        }
        {...extra}
      />
    </label>
  )
  const submit = async (e) => {
    e.preventDefault()
    const item = {
      ...p,
      name: p.name.trim() || p.host.trim(),
      user: p.user.trim(),
      host: p.host.trim(),
      group: p.group.trim(),
    }
    if (busy) return
    const openNow = e.nativeEvent.submitter?.value !== 'save'
    const value = secret.current.value
    if (!openNow && value && !remember) {
      fail('Activa el Llavero o elige Guardar y conectar para usarla una vez.')
      return
    }
    const action = value && remember ? 'save' : clearStored ? 'forget' : 'keep'
    saving(true)
    try {
      const result = await invoke('save_host', {
        item,
        action,
        password: action === 'save' ? value : null,
      })
      if (secret.current) secret.current.value = ''
      await refresh()
      close()
      if (openNow) connect(result, remember ? null : value)
    } catch (e) {
      fail(String(e))
    } finally {
      saving(false)
    }
  }
  const remove = async () => {
    if (
      await confirm(
        '¿Eliminar «' +
          p.name +
          '»' +
          (initial.saved
            ? ' y su contraseña del Llavero'
            : ' de tus conexiones') +
          '?',
        {
          title: 'Puerto',
          kind: 'warning',
        },
      )
    ) {
      try {
        saving(true)
        await invoke('remove', { id: p.id })
        await refresh()
        close()
      } catch (e) {
        fail(String(e))
      } finally {
        saving(false)
      }
    }
  }
  const tcp = { type: 'number', min: 1, max: 65535 }
  return (
    <Modal
      title={p.id ? 'Editar conexión' : 'Nueva conexión SSH'}
      close={close}
    >
      <form onSubmit={submit} autoComplete="off" aria-busy={busy}>
        <div className="row">
          {field('name', 'Nombre', 'Mi servidor')}
          {field('group', 'Carpeta', 'Sin carpeta', { list: 'groups' })}
          <datalist id="groups">
            {groups.map((g) => (
              <option key={g}>{g}</option>
            ))}
          </datalist>
        </div>
        <div className="row">
          {field('host', 'Host o alias SSH', 'servidor.ejemplo.com', {
            required: true,
            autoFocus: true,
          })}
          <div style={{ width: 105 }}>
            {field('port', 'Puerto', 'Auto', tcp)}
          </div>
        </div>
        <div className="row">
          {field('user', 'Usuario', 'Por defecto')}
          {field('key', 'Clave privada', 'Agente SSH o llavero', {
            readOnly: true,
            onClick: async () => {
              const k = await invoke('identity')
              if (k) update('key', k)
            },
          })}
          <Icon
            title={p.key ? 'Quitar clave' : 'Elegir clave'}
            onClick={async () => {
              if (p.key) update('key', '')
              else {
                const k = await invoke('identity')
                if (k) update('key', k)
              }
            }}
          >
            {p.key ? <X /> : <KeyRound />}
          </Icon>
        </div>
        <div className="credential">
          <label htmlFor="ssh-password">Contraseña SSH</label>
          <div className="secret">
            <input
              id="ssh-password"
              ref={secret}
              type={reveal ? 'text' : 'password'}
              autoComplete="new-password"
              autoCorrect="off"
              autoCapitalize="none"
              spellCheck={false}
              placeholder={
                stored && remember
                  ? 'Guardada · escribe para reemplazarla'
                  : 'Opcional · se solicitará al conectar'
              }
              onChange={(e) => {
                mark(!!e.target.value)
                fail('')
              }}
            />
            <Icon
              title={reveal ? 'Ocultar contraseña' : 'Mostrar contraseña'}
              onClick={() => show(!reveal)}
            >
              {reveal ? <EyeOff /> : <Eye />}
            </Icon>
          </div>
          <label className="toggle">
            <input
              type="checkbox"
              checked={remember}
              onChange={(e) => {
                rememberIt(e.target.checked)
                fail('')
              }}
            />
            Guardar en el Llavero de macOS
          </label>
          {clearStored && (
            <p className="warn">
              {changed ? 'Cambiaste el destino. ' : ''}Al guardar se quitará la
              contraseña anterior del Llavero.
            </p>
          )}
          {typed && !remember && <p>Se usará solo en esta conexión.</p>}
          {stored && !typed && remember && (
            <p>La contraseña guardada se usará al conectar.</p>
          )}
        </div>
        <label className="toggle">
          <input
            type="checkbox"
            checked={!!p.tunnel}
            onChange={() =>
              update(
                'tunnel',
                p.tunnel
                  ? null
                  : { local: 8080, host: 'localhost', remote: 80 },
              )
            }
          />
          <Network /> Túnel local SSH
        </label>
        {p.tunnel && (
          <div className="row">
            {Object.entries({
              local: 'Puerto local',
              host: 'Destino',
              remote: 'Puerto remoto',
            }).map(([k, label]) => (
              <label key={k}>
                {label}
                <input
                  required
                  {...(k === 'host' ? {} : tcp)}
                  value={p.tunnel[k] ?? ''}
                  onChange={(e) =>
                    update('tunnel', {
                      ...p.tunnel,
                      [k]:
                        k === 'host'
                          ? e.target.value
                          : e.target.valueAsNumber || null,
                    })
                  }
                />
              </label>
            ))}
          </div>
        )}
        {error && <p className="error">{error}</p>}
        <footer>
          {p.id && (
            <Icon disabled={busy} title="Eliminar conexión" onClick={remove}>
              <Trash2 />
            </Icon>
          )}
          <span className="grow" />
          <button
            disabled={busy}
            type="submit"
            className="primary"
            value="connect"
          >
            Guardar y conectar <ArrowRight />
          </button>
          <button
            type="submit"
            className="border"
            disabled={busy || (typed && !remember)}
            value="save"
            style={{ order: -1 }}
          >
            Solo guardar
          </button>
        </footer>
      </form>
    </Modal>
  )
}
export function Settings({ font, theme, change, close, importFile }) {
  return (
    <Modal title="Preferencias" close={close}>
      <h3>Colores de la terminal</h3>
      <div className="row">
        {Object.entries(themes).map(([name, t]) => (
          <button
            className={'swatch ' + (theme === name ? 'chosen' : '')}
            key={name}
            onClick={() => change('theme', name)}
          >
            <span style={{ background: t.background, color: t.foreground }}>
              <b style={{ color: t.cursor }}>❯</b> Aa
            </span>
            {name}
            {theme === name && <Check size={13} />}
          </button>
        ))}
      </div>
      <div className="line">
        <span>Tamaño de letra</span>
        <span className="grow" />
        <button className="icon" onClick={() => change('font', font - 1)}>
          −
        </button>
        <code>{font} px</code>
        <button className="icon" onClick={() => change('font', font + 1)}>
          +
        </button>
      </div>
      <button className="border" onClick={importFile}>
        <FolderOpen /> Importar conexiones de Electerm
      </button>
      <p>
        Importa perfiles SSH desde un archivo JSON. Se omiten claves privadas,
        contraseñas y conexiones repetidas.
      </p>
      <h3>Atajos de teclado</h3>
      <div className="keys">
        {[
          'Terminal local',
          'Conexión SSH',
          'Dividir panel',
          'Cerrar panel',
          'Buscar texto',
          'Barra lateral',
        ].map((label, i) => (
          <div key={label}>
            {label}
            <kbd>⌘ {['T', 'N', 'D', 'W', 'F', 'B'][i]}</kbd>
          </div>
        ))}
      </div>
      <footer>
        <small>Puerto 0.2.0 · Apple Silicon</small>
        <span className="grow" />
        <button className="primary" onClick={close}>
          Listo
        </button>
      </footer>
    </Modal>
  )
}
const size = (n) =>
  n < 1024
    ? n + ' B'
    : n < 1048576
      ? (n / 1024).toFixed(1) + ' KB'
      : (n / 1048576).toFixed(1) + ' MB'
export function Files({ id, close, notify }) {
  const [data, set] = useState({ path: '.', entries: [] }),
    [busy, wait] = useState(''),
    [error, fail] = useState(''),
    [hidden, toggle] = useState(false),
    [drag, dragging] = useState(false)
  const box = useRef()
  async function run(label, action) {
    if (busy) return
    wait(label)
    fail('')
    try {
      await action()
    } catch (e) {
      fail(String(e))
    } finally {
      wait('')
    }
  }
  const read = async (path) => set(await invoke('list', { id, path }))
  const open = (path) => run('Leyendo carpeta…', () => read(path))
  const upload = (paths = []) =>
    run('Subiendo…', async () => {
      const n = await invoke('upload', { id, dir: data.path, paths })
      if (n) {
        notify(n === 1 ? 'Archivo subido' : n + ' archivos subidos')
        await read(data.path)
      }
    })
  useEffect(() => {
    open('.')
  }, [])
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      const rect = box.current?.getBoundingClientRect()
      if (!rect) return
      const inside = p.position && p.position.x / devicePixelRatio >= rect.left
      dragging(!!inside && p.type !== 'drop')
      if (inside && p.type === 'drop') upload(p.paths)
    })
    return () => {
      un.then((fn) => fn())
    }
  }, [data, busy])
  const join = (name) => data.path.replace(/\/$/, '') + '/' + name
  const download = (path) =>
    run('Descargando…', async () => {
      if (await invoke('download', { id, path })) notify('Descarga completada')
    })
  const entries = data.entries.filter((e) => hidden || !e.name.startsWith('.'))
  return (
    <aside className={'files ' + (drag ? 'drop' : '')} ref={box}>
      <header>
        <FolderOpen /> Archivos SFTP
        <span className="grow" />
        <Icon title="Actualizar" onClick={() => open(data.path)}>
          <RefreshCw />
        </Icon>
        <Icon title="Cerrar SFTP" onClick={close}>
          <X />
        </Icon>
      </header>
      <div className="line">
        <Icon title="Subir un nivel" onClick={() => open(join('..'))}>
          <ArrowUp />
        </Icon>
        <input
          key={data.path}
          defaultValue={data.path}
          onKeyDown={(e) => e.key === 'Enter' && open(e.target.value)}
        />
      </div>
      {error && <p className="error">{error}</p>}
      <div className="scroll grow">
        {entries.map((f) => (
          <button
            className="file"
            key={f.name}
            title={f.name}
            onClick={() =>
              f.dir ? open(join(f.name)) : download(join(f.name))
            }
          >
            {f.dir ? <Folder className="accent" /> : <File />}
            <span>{f.name}</span>
            {!f.dir && (
              <>
                <small>{size(f.bytes)}</small>
                <Download size={13} />
              </>
            )}
          </button>
        ))}
        {!entries.length && !busy && !error && <p>Carpeta vacía</p>}
      </div>
      <label className="toggle">
        <input
          type="checkbox"
          checked={hidden}
          onChange={() => toggle(!hidden)}
        />{' '}
        Mostrar ocultos
      </label>
      <button className="border" disabled={!!busy} onClick={() => upload()}>
        <Upload />
        {busy || 'Subir archivos'}
      </button>
      <small>También puedes arrastrarlos aquí.</small>
    </aside>
  )
}
