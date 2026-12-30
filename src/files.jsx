import React, { useState, useRef, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { confirm } from '@tauri-apps/plugin-dialog'
import {
  ArrowUp,
  RefreshCw,
  Folder,
  FolderOpen,
  File,
  Upload,
  Download,
  X,
  Trash2,
  Ellipsis,
  Pencil,
  Eye,
  AppWindow,
  Square,
  CloudCheck,
  LoaderCircle,
  Link2,
  FileText,
  RotateCw,
  FolderSearch,
} from 'lucide-react'
import { Icon } from './panels'
import { selectFiles, visibleFiles } from './selection'

const size = (n) =>
  n < 1024
    ? n + ' B'
    : n < 1048576
      ? (n / 1024).toFixed(1) + ' KB'
      : n < 1073741824
        ? (n / 1048576).toFixed(1) + ' MB'
        : (n / 1073741824).toFixed(2) + ' GB'
const status = {
  watching: 'Se subirá al guardar',
  saved: 'Guardado en el servidor',
  uploading: 'Subiendo cambios…',
  error: 'Sincronización pausada',
  retry: 'Reintentando…',
}
const locations = new Map()
export function Files({ id, close, notify }) {
  const [data, set] = useState({ path: locations.get(id) || '.', entries: [] })
  const [busy, wait] = useState(''),
    [error, fail] = useState(''),
    [hidden, toggle] = useState(false),
    [drag, dragging] = useState(false)
  const [selection, select] = useState(new Set()),
    [menu, showMenu] = useState(null),
    [edits, track] = useState([])
  const box = useRef(),
    anchor = useRef(null),
    mark = useRef(),
    pathField = useRef(),
    pending = useRef(false),
    latest = useRef(data.path)
  const entries = data.entries.filter((f) => hidden || !f.name.startsWith('.'))
  const files = visibleFiles(entries, hidden),
    names = files.map((f) => f.name)
  const chosen = files.filter((f) => selection.has(f.name)),
    count = chosen.length
  const all = !!count && count === files.length
  const join = (name) => data.path.replace(/\/$/, '') + '/' + name
  const active = (f) => edits.some((e) => e.path === join(f.name))
  const clear = () => {
    select(new Set())
    anchor.current = null
    showMenu(null)
  }
  const selectAll = () => {
    select(new Set(all ? [] : names))
    anchor.current = null
  }
  const refreshEdits = async () => track(await invoke('edit_list', { id }))
  async function run(label, action) {
    if (pending.current) return
    pending.current = true
    showMenu(null)
    wait(label)
    fail('')
    try {
      await action()
    } catch (e) {
      fail(String(e))
    } finally {
      pending.current = false
      wait('')
    }
  }
  async function read(path, reset = true) {
    const response = await invoke('list', { id, path })
    if (!reset && response.path !== latest.current) return
    latest.current = response.path
    locations.set(id, response.path)
    set(response)
    if (pathField.current) pathField.current.value = response.path
    if (reset) clear()
  }
  const open = (path) => run('Leyendo carpeta…', () => read(path))
  const report = async (result, verb, reload) => {
    if (result.done)
      notify(
        verb +
          ' · ' +
          result.done +
          (result.done === 1 ? ' archivo' : ' archivos'),
      )
    if (reload && (result.done || result.errors.length)) await read(data.path)
    if (result.errors.length) fail(result.errors.join('\n'))
  }
  const upload = (paths = []) =>
    run('Subiendo…', async () =>
      report(
        await invoke('upload', { id, dir: data.path, paths }),
        'Subida completada',
        true,
      ),
    )
  const download = (items) =>
    run('Descargando ' + items.length + '…', async () =>
      report(
        await invoke('download', {
          id,
          dir: data.path,
          names: items.map((f) => f.name),
        }),
        'Descarga completada',
        false,
      ),
    )
  const remove = (items) =>
    run('Eliminando…', async () =>
      report(
        await invoke('delete_files', { id, dir: data.path, items }),
        'Eliminados',
        true,
      ),
    )
  const edit = (f, editor) =>
    run('Abriendo copia local…', async () => {
      if (
        await invoke('edit_file', { id, dir: data.path, name: f.name, editor })
      ) {
        await refreshEdits()
        notify('Los cambios se subirán al guardar en la misma ruta.')
      }
    })
  const control = (e, action) =>
    run('Edición…', async () => {
      if (
        action === 'stop' &&
        !(await confirm(
          '¿Dejar de subir los cambios de «' +
            e.path.split('/').pop() +
            '»? La copia local se conservará en la caché de Puerto.',
          {
            title: 'Finalizar edición',
            okLabel: 'Finalizar',
            cancelLabel: 'Cancelar',
          },
        ))
      )
        return
      await invoke('edit_action', { token: e.token, action })
      await refreshEdits()
    })
  function choose(e, f, checkbox = false) {
    if (busy) return
    select(
      selectFiles(names, selection, anchor.current, f.name, {
        range: e.shiftKey,
        add: checkbox || e.metaKey || e.ctrlKey,
      }),
    )
    if (!e.shiftKey) anchor.current = f.name
    showMenu(null)
  }
  function actions(e, f) {
    e.preventDefault()
    e.stopPropagation()
    if (busy || f.dir || f.link) return
    const group = selection.has(f.name) ? chosen : [f]
    if (!selection.has(f.name)) {
      select(new Set([f.name]))
      anchor.current = f.name
    }
    const pos = e.currentTarget.getBoundingClientRect()
    const x = e.type === 'contextmenu' ? e.clientX : pos.right
    const y = e.type === 'contextmenu' ? e.clientY : pos.bottom
    showMenu({
      items: group,
      x: Math.max(8, Math.min(x - 202, window.innerWidth - 222)),
      y: Math.max(
        8,
        Math.min(y + 3, window.innerHeight - (group.length === 1 ? 278 : 130)),
      ),
    })
  }
  function key(e) {
    if (e.target.tagName === 'INPUT' && e.target.type === 'text') return
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'a') {
      e.preventDefault()
      select(new Set(names))
    }
    if (count && (e.key === 'Delete' || (e.key === 'Backspace' && e.metaKey))) {
      e.preventDefault()
      remove(chosen)
    }
  }
  useEffect(() => {
    if (mark.current) mark.current.indeterminate = count > 0 && !all
  }, [count, all])
  useEffect(() => {
    open(data.path)
    refreshEdits().catch(notify)
    const sync = listen('sftp-edit', ({ payload: e }) => {
      if (e.id !== id) return
      refreshEdits().catch(notify)
      if (e.status === 'saved' && !pending.current)
        read(latest.current, false).catch((e) => fail(String(e)))
    })
    return () => {
      sync.then((fn) => fn())
    }
  }, [id])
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
  useEffect(() => {
    if (!menu) return
    const dismiss = (e) => {
      if (e.type === 'keydown' && e.key !== 'Escape') return
      if (e.type === 'pointerdown' && e.target.closest('.sftp-menu')) return
      showMenu(null)
    }
    document.addEventListener('pointerdown', dismiss, true)
    window.addEventListener('keydown', dismiss)
    window.addEventListener('resize', dismiss)
    return () => {
      document.removeEventListener('pointerdown', dismiss, true)
      window.removeEventListener('keydown', dismiss)
      window.removeEventListener('resize', dismiss)
    }
  }, [menu])
  return (
    <aside
      className={'files ' + (drag ? 'drop' : '')}
      ref={box}
      onKeyDown={key}
      aria-label="Explorador SFTP"
    >
      <header>
        <FolderOpen /> Archivos SFTP
        <span className="grow" />
        <Icon
          title="Actualizar"
          disabled={!!busy}
          onClick={() => open(data.path)}
        >
          <RefreshCw />
        </Icon>
        <Icon title="Cerrar SFTP" onClick={close}>
          <X />
        </Icon>
      </header>
      <div className="line">
        <Icon
          title="Subir un nivel"
          disabled={!!busy || data.path === '/'}
          onClick={() => open(join('..'))}
        >
          <ArrowUp />
        </Icon>
        <input
          type="text"
          aria-label="Ruta remota"
          ref={pathField}
          defaultValue={data.path}
          onKeyDown={(e) => e.key === 'Enter' && open(e.target.value)}
        />
      </div>
      <div className="file-tools">
        <label title="Seleccionar todos los archivos visibles">
          <input
            type="checkbox"
            ref={mark}
            checked={all}
            onChange={selectAll}
            disabled={!!busy || !files.length}
            aria-label="Seleccionar todos los archivos visibles"
          />
          {count ? count + ' de ' + files.length : 'Todos'}
        </label>
        <span className="grow" />
        <Icon
          title="Abrir con…"
          disabled={!!busy || count !== 1}
          onClick={(e) => actions(e, chosen[0])}
        >
          <Pencil />
        </Icon>
        <Icon
          title="Descargar selección"
          disabled={!count || !!busy}
          onClick={() => download(chosen)}
        >
          <Download />
        </Icon>
        <Icon
          title="Eliminar selección del servidor"
          disabled={!count || !!busy || chosen.some(active)}
          onClick={() => remove(chosen)}
        >
          <Trash2 />
        </Icon>
      </div>
      {error && (
        <div className="file-error" role="alert">
          <p>{error}</p>
          <Icon title="Descartar aviso" onClick={() => fail('')}>
            <X />
          </Icon>
        </div>
      )}
      <div
        className="scroll grow listing"
        onScroll={() => showMenu(null)}
        onClick={(e) => e.target === e.currentTarget && clear()}
      >
        {entries.map((f) => {
          const normal = !f.dir && !f.link,
            checked = normal && selection.has(f.name)
          return (
            <div
              key={f.name}
              className={'file-row ' + (checked ? 'picked' : '')}
              onContextMenu={(e) => actions(e, f)}
            >
              {normal ? (
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={!!busy}
                  aria-label={'Seleccionar ' + f.name}
                  onClick={(e) => choose(e, f, true)}
                  onChange={() => {}}
                />
              ) : (
                <span className="file-space" />
              )}
              <button
                className="file"
                disabled={!!busy || f.link}
                title={f.link ? 'Enlace simbólico · ' + f.name : f.name}
                onClick={(e) => (f.dir ? open(join(f.name)) : choose(e, f))}
                onDoubleClick={() => normal && edit(f, 'choose')}
              >
                {f.dir ? (
                  <Folder className="accent" />
                ) : f.link ? (
                  <Link2 />
                ) : active(f) ? (
                  <Pencil className="accent" />
                ) : (
                  <File />
                )}
                <span>{f.name}</span>
                {normal && <small>{size(f.bytes)}</small>}
              </button>
              {normal && (
                <Icon
                  title={'Opciones de ' + f.name}
                  disabled={!!busy}
                  onClick={(e) => actions(e, f)}
                >
                  <Ellipsis />
                </Icon>
              )}
            </div>
          )
        })}
        {!entries.length && !busy && !error && <p>Carpeta vacía</p>}
      </div>
      {menu && (
        <div
          className="sftp-menu"
          role="menu"
          style={{ top: menu.y, left: menu.x }}
        >
          <strong title={menu.items[0].name}>
            {menu.items.length === 1
              ? menu.items[0].name
              : menu.items.length + ' seleccionados'}
          </strong>
          {menu.items.length === 1 && (
            <>
              <button onClick={() => edit(menu.items[0], 'text')}>
                <FileText /> Editar con TextEdit
              </button>
              <button onClick={() => edit(menu.items[0], 'preview')}>
                <Eye /> Vista Previa
              </button>
              <button onClick={() => edit(menu.items[0], 'choose')}>
                <AppWindow /> Abrir con…
              </button>
              <small>Los cambios se suben al guardar.</small>
            </>
          )}
          <button onClick={() => download(menu.items)}>
            <Download /> Descargar{menu.items.length > 1 ? ' selección' : ''}…
          </button>
          <button
            className="danger"
            disabled={menu.items.some(active)}
            onClick={() => remove(menu.items)}
          >
            <Trash2 /> Eliminar del servidor…
          </button>
        </div>
      )}
      {edits.length > 0 && (
        <div className="sync-list scroll">
          {edits.map((e) => (
            <div key={e.token} className="sync-card">
              <div>
                {e.status === 'uploading' ? (
                  <LoaderCircle className="spin" />
                ) : e.status === 'saved' ? (
                  <CloudCheck className="accent" />
                ) : (
                  <Pencil />
                )}
                <section title={e.path}>
                  <strong>{e.path.split('/').pop()}</strong>
                  <small className={e.error ? 'error' : ''}>
                    {status[e.status]}
                  </small>
                </section>
                {e.error && (
                  <Icon
                    title="Reintentar sincronización"
                    onClick={() => control(e, 'retry')}
                  >
                    <RotateCw />
                  </Icon>
                )}
                <Icon
                  title="Mostrar copia local en Finder"
                  onClick={() => control(e, 'reveal')}
                >
                  <FolderSearch />
                </Icon>
                <Icon
                  title="Finalizar edición"
                  disabled={e.status === 'uploading'}
                  onClick={() => control(e, 'stop')}
                >
                  <Square />
                </Icon>
              </div>
              {e.error && <p className="error">{e.error}</p>}
            </div>
          ))}
        </div>
      )}
      {busy && (
        <div className="file-busy" role="status">
          <LoaderCircle className="spin" />
          {busy}
        </div>
      )}
      <label className="toggle">
        <input
          type="checkbox"
          disabled={!!busy}
          checked={hidden}
          onChange={() => {
            toggle(!hidden)
            clear()
          }}
        />
        Mostrar ocultos
      </label>
      <button className="border" disabled={!!busy} onClick={() => upload()}>
        <Upload />
        Subir archivos
      </button>
      <small>También puedes arrastrarlos aquí.</small>
    </aside>
  )
}
