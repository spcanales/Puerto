import { pc, windows, fileKey } from './platform.js'
import React, { useState, useRef, useEffect, useSyncExternalStore } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import {
  percentage,
  measuring,
  size,
  formatRemaining,
  insidePanel,
  createTransfer,
  affectsDirectory,
} from './transfer'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { confirm } from '@tauri-apps/plugin-dialog'
import {
  Copy,
  Scissors,
  ClipboardPaste,
  FolderInput,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  Pause,
  Gauge,
  Clock3,
  Play,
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
  FolderPlus,
  FolderUp,
  TextCursorInput,
} from 'lucide-react'
import { Icon } from './panels'
import {
  selectFiles,
  visibleItems,
  hasActiveEdit,
  canPaste,
  afterMove,
} from './selection'

import { useRemoteDrag } from './remoteDrag'

function operation(job) {
  if (job.paste === 'move')
    return {
      label: 'Movimiento',
      activity: 'Moviendo',
      done: 'Movimiento completado',
      title: 'Mover en el servidor',
      Icon: FolderInput,
    }
  if (job.paste === 'copy')
    return {
      label: 'Copia',
      activity: 'Copiando',
      done: 'Copia completada',
      title: 'Copiar en el servidor',
      Icon: Copy,
    }
  return job.upload
    ? {
        label: 'Subida',
        activity: 'Subiendo',
        done: 'Subida completada',
        title: 'Subida al servidor',
        Icon: Upload,
      }
    : {
        label: 'Descarga',
        activity: 'Descargando',
        done: 'Descarga completada',
        title: pc ? 'Descarga al equipo' : 'Descarga al Mac',
        Icon: Download,
      }
}
const status = {
  watching: 'Se subirá al guardar',
  saved: 'Guardado en el servidor',
  uploading: 'Subiendo cambios…',
  error: 'Sincronización pausada',
  retry: 'Reintentando…',
}
function NameDialog({ item, dir, close, save }) {
  const ref = useRef(),
    input = useRef()
  const [name, change] = useState(item?.name ?? '')
  const [busy, wait] = useState(false),
    [error, fail] = useState('')
  const title = item
    ? item.dir
      ? 'Renombrar carpeta'
      : 'Renombrar archivo'
    : 'Nueva carpeta'
  useEffect(() => {
    const dialog = ref.current
    dialog.showModal()
    const dot = item && !item.dir ? item.name.lastIndexOf('.') : -1
    input.current.focus()
    input.current.setSelectionRange(
      0,
      dot > 0 ? dot : input.current.value.length,
    )
    return () => dialog.close()
  }, [])
  async function submit(e) {
    e.preventDefault()
    if (busy || !name.trim() || item?.name === name) return
    if (name === '.' || name === '..' || name.includes('/'))
      return fail('Usa un solo nombre sin barras.')
    wait(true)
    try {
      await save(name)
    } catch (e) {
      fail(String(e))
      wait(false)
    }
  }
  return (
    <dialog
      ref={ref}
      className="modal file-name"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault()
        if (!busy) close()
      }}
    >
      <form onSubmit={submit}>
        <header>
          <h2>{title}</h2>
          <Icon title="Cerrar" onClick={close} disabled={busy}>
            <X />
          </Icon>
        </header>
        <p title={dir}>
          <FolderOpen />
          {dir}
        </p>
        <label>
          {item ? 'Nuevo nombre' : 'Nombre de la carpeta'}
          <input
            ref={input}
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={name}
            onChange={(e) => {
              change(e.target.value)
              fail('')
            }}
            disabled={busy}
          />
        </label>
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <footer>
          <span className="grow" />
          <button type="button" onClick={close} disabled={busy}>
            Cancelar
          </button>
          <button
            type="submit"
            className="primary"
            disabled={busy || !name.trim() || name === item?.name}
          >
            {busy ? 'Guardando…' : item ? 'Renombrar' : 'Crear carpeta'}
          </button>
        </footer>
      </form>
    </dialog>
  )
}

function ConflictDialog({ job, conflict, request, defer }) {
  const ref = useRef()
  const [name, setName] = useState(conflict.suggested)
  const [all, setAll] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, fail] = useState(conflict.error)
  const { path, existing, incoming, replaceable, token } = conflict
  const { title, Icon: Direction } = operation(job)
  const original = path.split(/[\\/]/).pop()
  const valid =
    name.trim() &&
    name !== original &&
    !['.', '..'].includes(name) &&
    !name.includes('/')
  useEffect(() => {
    const dialog = ref.current
    dialog.showModal()
    return () => dialog.close()
  }, [])
  async function decide(choice) {
    if (busy) return
    setBusy(true)
    try {
      const transferId = job.transferId
      if (choice === 'cancel')
        await request('transfer_action', { transferId, action: 'cancel' })
      else
        await request('resolve_conflict', {
          transferId,
          answer: {
            token,
            choice,
            all,
            name: choice === 'rename' ? name : null,
          },
        })
    } catch (e) {
      fail(String(e))
      setBusy(false)
    }
  }
  return (
    <dialog
      ref={ref}
      className="modal conflict"
      aria-labelledby="conflict-title"
      onCancel={(e) => {
        e.preventDefault()
        if (!busy) defer()
      }}
    >
      <header>
        <h2 id="conflict-title">
          {conflict.folder
            ? 'Ya existe un elemento con ese nombre'
            : 'El archivo ya existe'}
        </h2>
        <Icon title="Resolver más tarde" disabled={busy} onClick={defer}>
          <X />
        </Icon>
      </header>
      <div className="conflict-destination">
        <strong>
          <Direction /> {title}
        </strong>
        <div className="scroll" title={path}>
          {path.slice(0, -original.length)}
          <b>{original}</b>
        </div>
        <small>
          {conflict.folder ? 'Carpeta' : 'Entrante · ' + size(incoming)}{' '}
          {existing != null && '  /  Actual · ' + size(existing)}
        </small>
      </div>
      {!replaceable && (
        <p>
          {conflict.folder
            ? 'Se conservará el destino existente.'
            : existing == null
              ? 'El destino es una carpeta, un enlace o un archivo especial.'
              : 'El servidor no permite reemplazar archivos de forma segura.'}{' '}
          Puedes omitir el elemento o cambiarle el nombre.
        </p>
      )}
      <label>
        Nombre en destino si eliges Renombrar
        <input
          value={name}
          disabled={busy}
          onChange={(e) => {
            setName(e.target.value)
            fail('')
          }}
          spellCheck={false}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && valid) decide('rename')
          }}
        />
      </label>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <label className="toggle">
        <input
          type="checkbox"
          checked={all}
          disabled={busy}
          onChange={(e) => setAll(e.target.checked)}
        />
        Aplicar a todos los conflictos de esta transferencia
      </label>
      {all && (
        <p>
          Si eliges Renombrar, Puerto numerará las demás copias automáticamente.
        </p>
      )}
      <footer>
        <button disabled={busy} onClick={() => decide('cancel')}>
          Cancelar lote
        </button>
        <span className="grow" />
        <button
          className="replace border"
          disabled={busy || !replaceable}
          onClick={() => decide('overwrite')}
        >
          Sobrescribir
        </button>
        <button
          className="border"
          disabled={busy}
          onClick={() => decide('skip')}
        >
          Omitir
        </button>
        <button
          className="primary"
          disabled={busy || !valid}
          onClick={() => decide('rename')}
        >
          Renombrar
        </button>
      </footer>
    </dialog>
  )
}

const locations = new Map()
let nextTransfer = 0
function TransferBar({ job, request, dismiss, resolve }) {
  const info = useSyncExternalStore(job.subscribe, job.snapshot)
  const { paused, rate, remaining } = info
  const running = measuring(info)
  useEffect(() => {
    if (!running) return
    const timer = setInterval(job.tick, 500)
    return () => clearInterval(timer)
  }, [job, running])
  const [pending, setPending] = useState('')
  const [error, fail] = useState('')
  async function act(action) {
    if (pending) return
    setPending(action)
    fail('')
    try {
      await request('transfer_action', { transferId: job.transferId, action })
      if (action === 'cancel') return
      job.update({ paused: action === 'pause' })
    } catch (e) {
      fail(String(e))
    }
    setPending('')
  }
  const value = percentage(info)
  const { label: direction, activity, Icon: Direction } = operation(job)
  const name = info.name.split(/[\\/]/).pop() || job.dir
  const title = direction + ' · ' + name
  const status = info.failure
    ? 'Con errores'
    : pending === 'cancel'
      ? 'Cancelando…'
      : info.conflict
        ? 'En espera'
        : paused
          ? 'En pausa'
          : info.queued
            ? 'En cola'
            : !info.count
              ? 'Preparando…'
              : activity
  const path = /^(?:[A-Za-z]:)?[\\/]/.test(info.name) ? info.name : job.dir
  const toggle = paused ? 'Reanudar' : 'Pausar'
  return (
    <section
      className={'transfer' + (paused ? ' paused' : '')}
      role="group"
      aria-label={title}
    >
      <div className="transfer-head">
        <Direction aria-label={direction} />
        <strong className="transfer-name" title={path}>
          {name}
        </strong>
        {!info.failure && info.count > 0 && <b>{value} %</b>}
        {info.failure ? (
          <Icon title="Descartar aviso" onClick={dismiss}>
            <X />
          </Icon>
        ) : (
          value < 100 && (
            <>
              {info.conflict ? (
                <button
                  className="resolve"
                  disabled={!!pending}
                  onClick={resolve}
                >
                  Resolver
                </button>
              ) : (
                <Icon
                  title={toggle}
                  disabled={!!pending}
                  onClick={() => act(paused ? 'resume' : 'pause')}
                >
                  {paused ? <Play /> : <Pause />}
                </Icon>
              )}
              <Icon
                title="Cancelar"
                disabled={!!pending}
                onClick={() => act('cancel')}
              >
                <X />
              </Icon>
            </>
          )
        )}
      </div>
      {!info.failure && (
        <progress
          aria-label={'Progreso de ' + direction.toLowerCase() + ' de ' + name}
          max={100}
          value={info.count || paused || info.queued ? value : undefined}
        />
      )}
      <div className="transfer-info">
        <span role="status">{status}</span>
        <span className="grow" />
        {info.count > 1 && (
          <span title="Elementos completados">
            {info.completed}/{info.count}
          </span>
        )}
        {info.count > 0 && job.paste !== 'move' && (
          <span>
            {size(info.bytes)} de {size(info.total)}
          </span>
        )}
      </div>
      {info.total > 0 &&
        info.count > 0 &&
        value < 100 &&
        !info.failure &&
        !info.conflict &&
        pending !== 'cancel' && (
          <div className="transfer-metrics">
            <span title="Velocidad de transferencia">
              <Gauge aria-hidden="true" />
              {rate == null ? '—' : size(Math.round(rate)) + '/s'}
            </span>
            <span title="Tiempo restante estimado">
              <Clock3 aria-hidden="true" />
              {running && rate == null
                ? 'Calculando…'
                : 'Restante ' + formatRemaining(remaining)}
            </span>
          </div>
        )}
      <small className="transfer-path" title={path}>
        {job.dir}
      </small>
      {(info.failure || error) && (
        <p className="error" role="alert">
          {info.failure || error}
        </p>
      )}
    </section>
  )
}

function Transfers({ jobs, request, dismiss, resolve, waiting }) {
  const [folded, fold] = useState(false)
  return (
    <section className="transfers" aria-label="Transferencias SFTP">
      <button
        className="transfer-toggle"
        aria-expanded={!folded}
        onClick={() => fold(!folded)}
      >
        {folded ? <ChevronRight /> : <ChevronDown />} Transferencias{' '}
        <b>{jobs.length}</b>
        {waiting > 0 && (
          <span className="waiting">Por resolver · {waiting}</span>
        )}
      </button>
      <div className="transfer-list scroll" hidden={folded}>
        {jobs.map((job) => (
          <TransferBar
            key={job.transferId}
            job={job}
            request={request}
            dismiss={() => dismiss(job)}
            resolve={() => resolve(job)}
          />
        ))}
      </div>
    </section>
  )
}
export function Files({ id, panel, shown, close, notify }) {
  const { view } = panel
  const disposed = useRef(false),
    opening = useRef(null)
  const [clipboard, setClipboard] = useState(null)
  const [jobs, setJobs] = useState([])
  const [questions, setQuestions] = useState([])
  const activeQuestion = questions.find((q) => !q.deferred)
  const deferQuestion = (job, deferred) =>
    setQuestions((current) =>
      current.map((q) => (q.job === job ? { ...q, deferred } : q)),
    )
  const transfers = useRef(new Set())
  const revision = useRef(0)
  const refreshNeeded = useRef(false)
  const refreshing = useRef(false)
  const request = (cmd, params) => invoke(cmd, { ...params, id, view })

  const [data, set] = useState({ path: locations.get(id) || '.', entries: [] })
  const [busy, wait] = useState(''),
    [error, fail] = useState(''),
    [hidden, toggle] = useState(false),
    [drag, dragging] = useState(false)
  const [selection, select] = useState(new Set()),
    [menu, showMenu] = useState(null),
    [edits, track] = useState([])
  const [naming, showName] = useState(null)
  const box = useRef(),
    anchor = useRef(null),
    mark = useRef(),
    pathField = useRef(),
    pending = useRef(false),
    latest = useRef(data.path)
  const parent = data.path.slice(0, data.path.lastIndexOf('/')) || '/'
  const remoteDrag = useRemoteDrag(
    box,
    data.path,
    shown && !busy && !naming && !activeQuestion,
    paste,
  )
  const entries = data.entries.filter((f) => hidden || !f.name.startsWith('.'))
  const files = visibleItems(data.entries, hidden),
    names = files.map((f) => f.name)
  const chosen = files.filter((f) => selection.has(f.name)),
    count = chosen.length
  const all = !!count && count === files.length
  const join = (name) => data.path.replace(/\/$/, '') + '/' + name
  const active = (f) => hasActiveEdit(edits, join(f.name))
  const clear = () => {
    select(new Set())
    anchor.current = null
    showMenu(null)
  }
  const selectAll = () => {
    focusFiles()
    select(new Set(all ? [] : names))
    anchor.current = null
  }
  const refreshEdits = async () => track(await invoke('edit_list', { id }))
  async function run(label, action) {
    if (pending.current || disposed.current) return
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
      if (refreshNeeded.current) refreshDirectory(latest.current)
    }
  }
  // A completed upload must not redirect the user or replace a newer listing.
  async function refreshDirectory(dir) {
    if (
      disposed.current ||
      (!pending.current && !affectsDirectory(dir, latest.current))
    )
      return
    refreshNeeded.current = true
    if (pending.current || refreshing.current) return
    refreshing.current = true
    try {
      while (refreshNeeded.current && !pending.current && !disposed.current) {
        refreshNeeded.current = false
        const path = latest.current
        try {
          await read(path, false)
        } catch (e) {
          if (!pending.current && path === latest.current && !disposed.current)
            fail(String(e))
        }
      }
    } finally {
      refreshing.current = false
    }
  }
  async function read(path, reset = true) {
    const seq = ++revision.current
    if (!opening.current) {
      opening.current = request('open_files', {})
      try {
        await opening.current
      } catch (e) {
        opening.current = null
        throw e
      }
    }
    if (disposed.current) return
    const response = await request('list', { path })
    if (disposed.current || seq !== revision.current) return
    if (!reset && response.path !== latest.current) return
    latest.current = response.path
    locations.set(id, response.path)
    set(response)
    if (reset && pathField.current) pathField.current.value = response.path
    if (reset) clear()
  }
  const focusFiles = () => box.current?.focus({ preventScroll: true })
  const open = (path) =>
    run('Leyendo carpeta…', async () => {
      await read(path)
      if (shown) focusFiles()
    })
  function nameDialog(item = null) {
    showMenu(null)
    fail('')
    showName({ item })
  }
  async function saveName(name) {
    const { item } = naming
    await request('name_item', { dir: data.path, item, name })
    showName(null)
    if (name.startsWith('.')) toggle(true)
    notify(item ? 'Nombre actualizado' : 'Carpeta creada')
    await run('Actualizando…', async () => {
      await read(data.path)
      select(new Set([name]))
      anchor.current = name
      requestAnimationFrame(() =>
        box.current
          ?.querySelector('.file-row.picked')
          ?.scrollIntoView({ block: 'nearest' }),
      )
    })
  }
  const report = async (result, verb, reload) => {
    if (disposed.current) return
    if (result.cancelled) notify('Transferencia cancelada')
    else if (result.done)
      notify(
        verb +
          ' · ' +
          result.done +
          (result.done === 1 ? ' elemento' : ' elementos'),
      )
    if (reload && (result.cancelled || result.done || result.errors.length))
      await read(data.path)
    if (result.errors.length) fail(result.errors.join('\n'))
  }
  const dismiss = (job) =>
    setJobs((current) => current.filter((other) => other !== job))
  function remember(items, moving) {
    if (!items.length || items.some(active) || busy) return
    showMenu(null)
    fail('')
    setClipboard({ source: data.path, items, moving })
    focusFiles()
  }
  function paste(clip, dir) {
    showMenu(null)
    if (!canPaste(clip, dir))
      return fail('Elige otra carpeta fuera de la selección.')
    fail('')
    focusFiles()
    transfer(false, { clipboard: clip }, dir)
  }
  function shortcut(e, action) {
    if (
      busy ||
      naming ||
      e.target.closest(
        'dialog,.transfers,input:not([type=checkbox]),textarea,[contenteditable=true]',
      )
    )
      return
    if (action === 'paste' ? !clipboard : !count) return
    e.preventDefault()
    e.stopPropagation()
    if (action === 'paste') paste(clipboard, data.path)
    else if (chosen.some(active))
      fail('Finaliza la edición para copiar o mover la selección.')
    else remember(chosen, action === 'cut')
  }
  async function transfer(upload, params, dir = data.path) {
    if (disposed.current || pending.current) return
    showMenu(null)
    const clip = params.clipboard
    const transferId = String(++nextTransfer)
    const initial = upload
      ? params.paths[0]?.split(/[\\/]/).pop()
      : (clip?.items || params.items)[0]?.name
    const job = createTransfer(transferId, upload, dir, initial || '')
    if (clip) job.paste = clip.moving ? 'move' : 'copy'
    const progress = new Channel()
    const running = transfers.current
    running.add(job)
    let visible = false
    function show(value) {
      if (value.conflict || job.snapshot().conflict) {
        setQuestions((current) => {
          const rest = current.filter((q) => q.job !== job)
          return value.conflict
            ? [...rest, { job, conflict: value.conflict }]
            : rest
        })
      }
      job.update(value)
      if (!visible) {
        visible = true
        setJobs((current) => [job, ...current])
      }
    }
    progress.onmessage = (value) => {
      if (!disposed.current && running.has(job)) show(value)
    }
    try {
      const result = await request(
        clip ? 'paste_files' : upload ? 'upload' : 'download',
        {
          dir,
          transferId,
          progress,
          ...params,
        },
      )
      if (disposed.current) return
      if (clip?.moving && result.moved?.length) {
        setClipboard((current) => afterMove(current, clip.source, result.moved))
        if (latest.current === clip.source)
          select(
            (current) =>
              new Set([...current].filter((n) => !result.moved.includes(n))),
          )
      }
      const name =
        clip && result.done > 1
          ? result.done + ' elementos'
          : job.snapshot().name.split(/[\\/]/).pop() || dir
      if (result.errors.length) show({ failure: result.errors.join('\n') })
      else {
        dismiss(job)
        if (result.cancelled) notify('Transferencia cancelada · ' + name)
        else if (result.skipped)
          notify(
            (result.done ? 'Transferencia completada · ' : '') +
              (result.skipped === 1
                ? '1 elemento omitido'
                : result.skipped + ' elementos omitidos'),
          )
        else if (result.done) notify(operation(job).done + ' · ' + name)
      }
    } catch (e) {
      if (!disposed.current) show({ failure: String(e) })
    } finally {
      running.delete(job)
      if (job.snapshot().conflict) {
        job.update({ conflict: null })
        setQuestions((current) => current.filter((q) => q.job !== job))
      }
      if ((clip || (upload && visible)) && !disposed.current) {
        refreshDirectory(
          clip?.moving && affectsDirectory(clip.source, latest.current)
            ? clip.source
            : dir,
        )
      }
    }
  }
  const upload = (paths = [], folders = false) =>
    transfer(true, { paths, folders })
  const download = (items) => transfer(false, { items })
  const remove = (items) =>
    run('Revisando selección y eliminando tras confirmar…', async () =>
      report(
        await request('delete_files', { dir: data.path, items }),
        'Eliminados',
        true,
      ),
    )
  const edit = (f, editor) =>
    run('Abriendo copia local…', async () => {
      if (
        await request('edit_file', { dir: data.path, name: f.name, editor })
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
            e.path.split(/[\\/]/).pop() +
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
    focusFiles()
    select(
      selectFiles(names, selection, anchor.current, f.name, {
        range: e.shiftKey,
        add: checkbox || e.metaKey || e.ctrlKey,
      }),
    )
    if (!e.shiftKey) anchor.current = f.name
    showMenu(null)
  }
  function showActions(group, x, y) {
    const one = group.length === 1
    const dest = one && group[0].dir ? join(group[0].name) : data.path
    const height = !group.length
      ? 92
      : (one ? (group[0].dir ? 232 : 368) : 190) +
        (clipboard ? 38 : 0) +
        (group.some(active) ? 46 : 0)
    showMenu({
      items: group,
      dest,
      x: Math.max(8, Math.min(x - 202, window.innerWidth - 222)),
      y: Math.max(8, Math.min(y + 3, window.innerHeight - height)),
    })
  }
  function actions(e, f) {
    e.preventDefault()
    e.stopPropagation()
    if (busy || f.link) return
    const group = selection.has(f.name) ? chosen : [f]
    if (!selection.has(f.name)) {
      select(new Set([f.name]))
      anchor.current = f.name
    }
    const pos = e.currentTarget.getBoundingClientRect()
    const x = e.type === 'contextmenu' ? e.clientX : pos.right
    const y = e.type === 'contextmenu' ? e.clientY : pos.bottom
    showActions(group, x, y)
  }
  function key(e) {
    if (busy || naming || e.target.closest('.transfers, dialog')) return
    if (e.target.tagName === 'INPUT' && e.target.type === 'text') return
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey) {
      const action = { c: 'copy', x: 'cut', v: 'paste' }[e.key.toLowerCase()]
      if (action) {
        if (!e.repeat) shortcut(e, action)
        return
      }
    }
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'a') {
      e.preventDefault()
      select(new Set(names))
    }
    if (count === 1 && e.key === 'F2' && !active(chosen[0])) {
      e.preventDefault()
      nameDialog(chosen[0])
    }
    if (
      count &&
      !chosen.some(active) &&
      (e.key === 'Delete' || (e.key === 'Backspace' && e.metaKey))
    ) {
      e.preventDefault()
      remove(chosen)
    }
  }
  useEffect(() => {
    if (mark.current) mark.current.indeterminate = count > 0 && !all
  }, [count, all])
  useEffect(() => {
    disposed.current = false
    run('Conectando…', async () => {
      if (disposed.current) return
      await read(data.path)
      await refreshEdits()
    })
    const sync = listen('sftp-edit', ({ payload: e }) => {
      if (e.id !== id) return
      refreshEdits().catch(notify)
      if (e.status === 'saved') refreshDirectory(latest.current)
    })
    return () => {
      disposed.current = true
      opening.current?.then(() => request('close_files', {})).catch(() => {})
      sync.then((fn) => fn())
    }
  }, [id])
  async function requestClose() {
    if (
      (transfers.current.size || edits.length || busy) &&
      !(await confirm(
        'Se detendrán las operaciones y la sincronización de este explorador. Se conservarán las copias locales de edición y la terminal SSH seguirá abierta.',
        {
          title: 'Cerrar SFTP',
          okLabel: 'Cerrar SFTP',
          cancelLabel: 'Cancelar',
        },
      ))
    )
      return
    close()
  }
  useEffect(() => {
    panel.requestClose = requestClose
    return () => {
      delete panel.requestClose
    }
  })
  useEffect(() => {
    if (!shown) {
      showMenu(null)
      dragging(false)
      showName(null)
    }
  }, [shown])
  useEffect(() => {
    if (!shown || naming || busy || !data.path.startsWith('/')) return
    let listening = true
    const un = getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      if (
        !listening ||
        disposed.current ||
        document.querySelector('.shade, dialog[open]')
      )
        return
      const inside = insidePanel(
        p.position,
        box.current?.getBoundingClientRect(),
        devicePixelRatio,
      )
      dragging(inside && (p.type === 'over' || p.type === 'enter'))
      if (inside && p.type === 'drop' && p.paths?.length) upload(p.paths)
    })
    return () => {
      listening = false
      un.then((fn) => fn())
      dragging(false)
    }
  }, [data.path, busy, naming, shown])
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
      style={shown ? undefined : { display: 'none' }}
      className={'files ' + (drag ? 'drop' : '')}
      ref={box}
      tabIndex={-1}
      onKeyDown={key}
      onCopy={(e) => shortcut(e, 'copy')}
      onCut={(e) => shortcut(e, 'cut')}
      onPaste={(e) => shortcut(e, 'paste')}
      {...remoteDrag.events}
      aria-label="Explorador SFTP"
    >
      {remoteDrag.drag && (
        <div
          className={'remote-drag' + (remoteDrag.drag.dir ? ' ready' : '')}
          style={{ left: remoteDrag.drag.x, top: remoteDrag.drag.y }}
        >
          <FolderInput /> {remoteDrag.drag.dir ? 'Mover aquí' : 'Mover'} ·{' '}
          {remoteDrag.drag.count}
        </div>
      )}
      {shown && !naming && activeQuestion && (
        <ConflictDialog
          key={activeQuestion.conflict.token}
          job={activeQuestion.job}
          conflict={activeQuestion.conflict}
          request={request}
          defer={() => deferQuestion(activeQuestion.job, true)}
        />
      )}
      <header>
        <FolderOpen /> Archivos SFTP
        <span className="grow" />
        <Icon
          title="Nueva carpeta"
          disabled={!!busy || !data.path.startsWith('/')}
          onClick={() => nameDialog()}
        >
          <FolderPlus />
        </Icon>
        <Icon
          title="Actualizar"
          disabled={!!busy}
          onClick={() => open(data.path)}
        >
          <RefreshCw />
        </Icon>
        <Icon title="Cerrar SFTP" onClick={requestClose}>
          <X />
        </Icon>
      </header>
      <div className="line">
        <Icon
          title="Subir un nivel"
          data-drop-dir={data.path === '/' ? undefined : parent}
          data-over={remoteDrag.drag?.dir === parent || undefined}
          disabled={!!busy || data.path === '/'}
          onClick={() => open(parent)}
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
        <label title="Seleccionar todos los elementos visibles">
          <input
            type="checkbox"
            ref={mark}
            checked={all}
            onChange={selectAll}
            disabled={!!busy || !files.length}
            aria-label="Seleccionar todos los elementos visibles"
          />
          {count ? count + ' de ' + files.length : 'Todos'}
        </label>
        <span className="grow" />
        <Icon
          title={'Copiar selección ' + fileKey + 'C'}
          disabled={!!busy || !count || chosen.some(active)}
          onClick={() => remember(chosen, false)}
        >
          <Copy />
        </Icon>
        <Icon
          title={'Cortar selección ' + fileKey + 'X'}
          disabled={!!busy || !count || chosen.some(active)}
          onClick={() => remember(chosen, true)}
        >
          <Scissors />
        </Icon>
        <Icon
          title="Renombrar"
          disabled={!!busy || count !== 1 || active(chosen[0])}
          onClick={() => nameDialog(chosen[0])}
        >
          <TextCursorInput />
        </Icon>
        <Icon
          title="Abrir con…"
          disabled={!!busy || count !== 1 || chosen[0].dir}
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
      {clipboard && (
        <div className="remote-clipboard">
          <div
            title={
              clipboard.source +
              ' · ' +
              clipboard.items.map((f) => f.name).join(', ')
            }
          >
            <strong>
              {clipboard.moving ? 'Mover' : 'Copiar'} ·{' '}
              {clipboard.items.length === 1
                ? clipboard.items[0].name
                : clipboard.items.length + ' elementos'}
            </strong>
            <small>{clipboard.source}</small>
          </div>
          <button
            className="paste-here"
            title={
              canPaste(clipboard, data.path)
                ? 'Pegar en ' + data.path + ' (' + fileKey + 'V)'
                : 'Abre otra carpeta de destino'
            }
            disabled={!!busy || !canPaste(clipboard, data.path)}
            onClick={() => paste(clipboard, data.path)}
          >
            <ClipboardPaste /> Pegar aquí
          </button>
          <Icon
            title="Vaciar portapapeles SFTP"
            onClick={() => {
              setClipboard(null)
              showMenu(null)
              focusFiles()
            }}
          >
            <X />
          </Icon>
        </div>
      )}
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
        onContextMenu={(e) => {
          if (e.target.closest('.file-row') || !clipboard || busy) return
          e.preventDefault()
          showActions([], e.clientX, e.clientY)
        }}
        onScroll={() => showMenu(null)}
        onClick={(e) => e.target === e.currentTarget && clear()}
      >
        {entries.map((f) => {
          const normal = !f.dir && !f.link,
            checked = !f.link && selection.has(f.name)
          return (
            <div
              key={f.name}
              className={
                'file-row ' +
                (checked ? 'picked' : '') +
                (clipboard?.moving &&
                data.path === clipboard.source &&
                clipboard.items.some((i) => i.name === f.name)
                  ? ' cut'
                  : '')
              }
              data-drop-dir={f.dir && !f.link ? join(f.name) : undefined}
              data-over={
                (f.dir && remoteDrag.drag?.dir === join(f.name)) || undefined
              }
              onContextMenu={(e) => actions(e, f)}
            >
              {!f.link ? (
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
                onPointerDown={(e) => {
                  const items = checked ? chosen : [f]
                  if (!f.link && !items.some(active)) remoteDrag.start(e, items)
                }}
                onDragStart={(e) => e.preventDefault()}
                disabled={!!busy || f.link}
                title={f.link ? 'Enlace simbólico · ' + f.name : f.name}
                onClick={(e) =>
                  f.dir && !e.metaKey && !e.ctrlKey && !e.shiftKey
                    ? open(join(f.name))
                    : choose(e, f)
                }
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
              {!f.link && (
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
          <strong title={menu.items[0]?.name || data.path}>
            {!menu.items.length
              ? data.path
              : menu.items.length === 1
                ? menu.items[0].name
                : menu.items.length + ' seleccionados'}
          </strong>
          {!!menu.items.length && (
            <>
              <button
                disabled={menu.items.some(active)}
                onClick={() => remember(menu.items, false)}
              >
                <Copy /> Copiar <kbd>{fileKey}C</kbd>
              </button>
              <button
                disabled={menu.items.some(active)}
                onClick={() => remember(menu.items, true)}
              >
                <Scissors /> Cortar <kbd>{fileKey}X</kbd>
              </button>
            </>
          )}
          {clipboard && (
            <button
              title={menu.dest}
              disabled={!canPaste(clipboard, menu.dest)}
              onClick={() => paste(clipboard, menu.dest)}
            >
              <ClipboardPaste />{' '}
              {menu.dest === data.path ? 'Pegar aquí' : 'Pegar en carpeta'}
              {menu.dest === data.path && <kbd>{fileKey}V</kbd>}
            </button>
          )}
          {menu.items.length === 1 && !menu.items[0].dir && (
            <>
              <button onClick={() => edit(menu.items[0], 'text')}>
                <FileText />{' '}
                {windows
                  ? 'Editar con Bloc de notas'
                  : pc
                    ? 'Editar como texto'
                    : 'Editar con TextEdit'}
              </button>
              <button onClick={() => edit(menu.items[0], 'preview')}>
                <Eye /> {pc ? 'Aplicación predeterminada' : 'Vista Previa'}
              </button>
              <button onClick={() => edit(menu.items[0], 'choose')}>
                <AppWindow /> Abrir con…
              </button>
              <small>Los cambios se suben al guardar.</small>
            </>
          )}
          {menu.items.length === 1 && (
            <button
              disabled={active(menu.items[0])}
              onClick={() => nameDialog(menu.items[0])}
            >
              <TextCursorInput /> Renombrar…
            </button>
          )}
          {!!menu.items.length && (
            <>
              <button onClick={() => download(menu.items)}>
                <Download /> Descargar
                {menu.items.length > 1 ? ' selección' : ''}…
              </button>
              <button
                className="danger"
                disabled={menu.items.some(active)}
                onClick={() => remove(menu.items)}
              >
                <Trash2 /> Eliminar del servidor…
              </button>
            </>
          )}
          {menu.items.some(active) && (
            <small>Finaliza la edición para modificar la selección.</small>
          )}
        </div>
      )}
      {naming && (
        <NameDialog
          item={naming.item}
          dir={data.path}
          close={() => showName(null)}
          save={saveName}
        />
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
                  <strong>{e.path.split(/[\\/]/).pop()}</strong>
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
                  title={
                    pc
                      ? 'Mostrar carpeta local'
                      : 'Mostrar copia local en Finder'
                  }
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
      {jobs.length > 0 && (
        <Transfers
          jobs={jobs}
          request={request}
          dismiss={dismiss}
          waiting={questions.length}
          resolve={(job) => deferQuestion(job, false)}
        />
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
      <div className="upload-actions">
        <button
          className="border"
          disabled={!!busy || !data.path.startsWith('/')}
          onClick={() => upload()}
        >
          <Upload />
          Subir archivos
        </button>
        <button
          className="border"
          disabled={!!busy || !data.path.startsWith('/')}
          onClick={() => upload([], true)}
        >
          <FolderUp />
          Subir carpeta
        </button>
      </div>
      {!jobs.length && (
        <small>
          Arrastra archivos o carpetas desde{' '}
          {pc ? 'el gestor de archivos' : 'Finder'}.
        </small>
      )}
      {drag && (
        <div className="drop-target">
          <FolderUp />
          <strong>Suelta aquí para subir</strong>
          <span>{data.path}</span>
        </div>
      )}
    </aside>
  )
}
