import { pc, windows, shortcut, appShortcut } from './platform.js'
import React, { useState, useEffect, useRef } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { confirm } from '@tauri-apps/plugin-dialog'
import {
  Plus,
  PanelLeft,
  Search,
  Settings2,
  Terminal,
  Server,
  Folder,
  FileInput,
  ChevronRight,
  Columns2,
  X,
  ArrowDown,
  ArrowUp,
  FolderOpen,
  Monitor,
  Pencil,
  Network,
  RotateCw,
  Command,
} from 'lucide-react'
import { supply } from './once'
import { Shell, live, themes } from './terminal'
import { Icon, Editor, Settings } from './panels'
import { Files } from './files'
import { useUpdates, UpdateNotice } from './updates'
import { listen } from '@tauri-apps/api/event'
import { address, empty, fromElecterm } from './profiles'
import logo from '../puerto.svg'
import './style.css'
import './files.css'
let counter = 1,
  browserCounter = 1
const fresh = (profile = null) => ({ id: counter++, profile })
const first = fresh()
const label = (p) => p.profile?.name || 'Local'
const focus = (id) =>
  requestAnimationFrame(() => {
    if (!document.querySelector('.shade, .find')) live.get(id)?.t.focus()
  })
function App() {
  const updates = useUpdates()
  const [tabs, setTabs] = useState([
      { id: first.id, panes: [first], active: first.id },
    ]),
    [current, activate] = useState(first.id)
  const [profiles, setProfiles] = useState([]),
    [filter, filterBy] = useState(''),
    [folders, fold] = useState({}),
    [side, sidebar] = useState(true)
  const [editor, edit] = useState(null),
    [settings, prefs] = useState(false),
    [browsers, browse] = useState({})
  const [finder, find] = useState(false),
    [query, search] = useState(''),
    [match, hit] = useState(true),
    [msg, setMsg] = useState('')
  const [font, setFont] = useState(Number(localStorage.font) || 14),
    [theme, setTheme] = useState(localStorage.puertoTheme || 'Puerto')
  const [sizes, dimensions] = useState({}),
    [codes, exit] = useState({})
  const upload = useRef(),
    timer = useRef(),
    filterEl = useRef(),
    strip = useRef()
  const tab = tabs.find((t) => t.id === current) || tabs[0]
  const id = tab.active,
    pane = tab.panes.find((p) => p.id === id),
    profile = pane.profile
  const sftp = browsers[id]
  const closeBrowser = (n) =>
    browse((old) => {
      const updated = { ...old }
      delete updated[n]
      return updated
    })
  const toggleBrowser = () => {
    if (sftp) {
      sftp.requestClose?.()
      return
    }
    if (codes[id] != null) return notify('La sesión SSH ha finalizado.')
    const panel = { view: String(browserCounter++) }
    browse((old) => ({ ...old, [id]: panel }))
  }
  function notify(message) {
    setMsg(String(message))
    clearTimeout(timer.current)
    timer.current = setTimeout(() => setMsg(''), 4200)
  }
  useEffect(() => {
    const subscription = listen('sftp-edit', ({ payload: e }) => {
      const name = e.path.split('/').pop()
      if (e.status === 'saved') notify(name + ' · Guardado en el servidor')
      if (e.error) notify(name + ' · ' + e.error)
    })
    return () => {
      subscription.then((fn) => fn())
    }
  }, [])
  const refresh = async () => setProfiles(await invoke('profiles'))
  useEffect(() => {
    refresh().catch(notify)
  }, [])
  useEffect(() => {
    find(false)
    search('')
    strip.current
      ?.querySelector('.active')
      ?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    focus(id)
  }, [id])
  const change = (k, v) => {
    if (k === 'font') {
      setFont((localStorage.font = Math.max(10, Math.min(28, v))))
    } else setTheme((localStorage.puertoTheme = v))
  }
  const select = (t) => {
    activate(t.id)
    focus(t.active)
  }
  function add(p = null, password = null) {
    const next = fresh(p)
    supply(next, password)
    setTabs((old) => [...old, { id: next.id, panes: [next], active: next.id }])
    activate(next.id)
  }
  function patch(t, values) {
    setTabs((old) => old.map((x) => (x.id === t.id ? { ...x, ...values } : x)))
  }
  function split() {
    if (tab.panes.length >= 2) {
      notify('Esta pestaña ya tiene dos paneles.')
      return
    }
    const next = fresh(profile)
    patch(tab, { panes: [...tab.panes, next], active: next.id })
  }
  function close(t, which) {
    for (const p of t.panes) if (!which || which === p.id) closeBrowser(p.id)
    const rest = t.panes.filter((p) => p.id !== which)
    if (which && rest.length) {
      patch(t, { panes: rest, active: rest[0].id })
      return
    }
    const left = tabs.filter((x) => x !== t)
    if (!left.length) {
      const next = fresh()
      setTabs([{ id: next.id, panes: [next], active: next.id }])
      activate(next.id)
      return
    }
    if (current === t.id) activate(left[Math.max(0, tabs.indexOf(t) - 1)].id)
    setTabs(left)
  }
  function reconnect(t, p) {
    closeBrowser(p.id)
    const next = fresh(p.profile)
    patch(t, {
      panes: t.panes.map((x) => (x === p ? next : x)),
      active: next.id,
    })
  }
  const closeModal = () => {
    if (updates.phase === 'installing') return
    edit(null)
    prefs(false)
    focus(id)
  }
  const hideFind = () => {
    find(false)
    live.get(id)?.search.clearDecorations()
    focus(id)
  }
  function seek(value, reverse = false) {
    search(value)
    const engine = live.get(id)?.search
    hit(!value || engine?.[reverse ? 'findPrevious' : 'findNext'](value))
  }
  useEffect(() => {
    function key(e) {
      if (document.querySelector('dialog[open]')) return
      if (e.key === 'Escape' && document.querySelector('.sftp-menu')) return
      if (e.key === 'Escape') {
        if (settings || editor) closeModal()
        else if (finder) hideFind()
        else if (sftp) toggleBrowser()
        else return
        e.preventDefault()
        return
      }
      if (settings || editor) return
      const k = appShortcut(e)
      if (!k) return
      const run = {
        t: () => add(),
        n: () => edit(empty),
        w: () => close(tab, id),
        d: split,
        b: () => sidebar(!side),
        f: () => {
          find(true)
          hit(true)
        },
        ',': () => prefs(true),
        k: () => live.get(id)?.t.clear(),
        '+': () => change('font', font + 1),
        '=': () => change('font', font + 1),
        '-': () => change('font', font - 1),
        0: () => change('font', 14),
        '[': () =>
          select(tabs[(tabs.indexOf(tab) + tabs.length - 1) % tabs.length]),
        ']': () => select(tabs[(tabs.indexOf(tab) + 1) % tabs.length]),
        l: () => {
          sidebar(true)
          requestAnimationFrame(() => filterEl.current?.focus())
        },
      }[k]
      if (run) {
        e.preventDefault()
        run()
      } else if (/^[1-9]$/.test(k) && tabs[+k - 1]) {
        e.preventDefault()
        select(tabs[+k - 1])
      }
    }
    document.addEventListener('keydown', key, true)
    return () => document.removeEventListener('keydown', key, true)
  })
  async function importFile(e) {
    const file = e.target.files?.[0]
    e.target.value = ''
    if (!file) return
    try {
      if (file.size > 10 * 1024 * 1024)
        throw new Error('El archivo supera los 10 MB.')
      const items = fromElecterm(JSON.parse(await file.text()), profiles)
      if (!items.length) return notify('No se encontraron perfiles SSH nuevos.')
      if (
        !(await confirm(
          'Se agregarán ' +
            items.length +
            ' perfiles SSH sin contraseñas ni claves. ¿Continuar?',
          { title: 'Importar Electerm' },
        ))
      )
        return
      await invoke('store', { items })
      await refresh()
      filterBy('')
      closeModal()
      notify('Perfiles importados: ' + items.length)
    } catch (e) {
      notify('No se pudo importar. ' + String(e))
    }
  }
  const filtered = profiles.filter((p) =>
    [p.name, address(p), p.group]
      .join(' ')
      .toLowerCase()
      .includes(filter.toLowerCase()),
  )
  const groups = Array.from(new Set(filtered.map((p) => p.group))).sort()
  return (
    <div
      className={pc ? 'app pc' : 'app'}
      style={{ '--term': themes[theme].background }}
    >
      <input
        type="file"
        ref={upload}
        hidden
        accept=".json,application/json"
        onChange={importFile}
      />
      <div
        className="top"
        inert={!!editor || settings}
        data-tauri-drag-region=""
      >
        <div
          className={'traffic ' + (side ? 'wide' : '')}
          data-tauri-drag-region=""
        >
          <Icon
            title={'Barra lateral  ' + shortcut + 'B'}
            onClick={() => sidebar(!side)}
          >
            <PanelLeft />
          </Icon>
        </div>
        <div className="tabs" ref={strip} data-tauri-drag-region="">
          {tabs.map((t) => {
            const p = t.panes.find((p) => p.id === t.active)
            return (
              <div
                className={'tab ' + (tab === t ? 'active' : '')}
                key={t.id}
                onClick={() => select(t)}
                title={address(p.profile)}
              >
                {t.panes.length === 2 ? (
                  <Columns2 />
                ) : p.profile ? (
                  <Server />
                ) : (
                  <Terminal />
                )}
                <span>{label(p)}</span>
                <Icon
                  title="Cerrar pestaña"
                  onClick={(e) => {
                    e.stopPropagation()
                    close(t)
                  }}
                >
                  <X />
                </Icon>
              </div>
            )
          })}
        </div>
        <Icon
          title={'Nueva terminal local  ' + shortcut + 'T'}
          onClick={() => add()}
        >
          <Plus />
        </Icon>
        <div className="grow" data-tauri-drag-region="" />
        <Icon
          title={'Buscar en la terminal  ' + shortcut + 'F'}
          onClick={() => (finder ? hideFind() : find(true))}
        >
          <Search />
        </Icon>
        <Icon
          title={'Dividir panel  ' + shortcut + 'D'}
          onClick={split}
          disabled={tab.panes.length === 2}
        >
          <Columns2 />
        </Icon>
        {profile && (
          <Icon title="Archivos SFTP" onClick={toggleBrowser}>
            <FolderOpen />
          </Icon>
        )}
      </div>
      <main inert={!!editor || settings}>
        {side && (
          <aside className="side">
            <div className="brand">
              <img src={logo} />
              Puerto
            </div>
            <button className="primary new" onClick={() => edit(empty)}>
              <Plus /> Nueva conexión <kbd>{shortcut}N</kbd>
            </button>
            <div className="filter">
              <Search />
              <input
                ref={filterEl}
                placeholder="Buscar conexiones"
                value={filter}
                onChange={(e) => filterBy(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && filtered.length) add(filtered[0])
                }}
              />
            </div>
            <div className="scroll grow">
              <h4>{pc ? 'EN ESTE EQUIPO' : 'EN ESTE MAC'}</h4>
              <button
                className={'local ' + (!profile ? 'here' : '')}
                onClick={() => add()}
              >
                <Monitor /> Terminal local <kbd>{shortcut}T</kbd>
              </button>
              <h4>
                SERVIDORES <span>{profiles.length}</span>
              </h4>
              {!profiles.length ? (
                <div className="empty">
                  <Server />
                  <b>Sin conexiones guardadas</b>
                  <button onClick={() => upload.current.click()}>
                    Importar desde Electerm
                  </button>
                </div>
              ) : !filtered.length ? (
                <p>Sin resultados</p>
              ) : null}
              {groups.map((g) => (
                <div key={g}>
                  {g && (
                    <button
                      className="group"
                      onClick={() => fold({ ...folders, [g]: !folders[g] })}
                    >
                      <ChevronRight
                        style={{ transform: folders[g] ? '' : 'rotate(90deg)' }}
                      />
                      <Folder />
                      {g}
                    </button>
                  )}
                  {(!g || !folders[g] || filter) &&
                    filtered
                      .filter((p) => p.group === g)
                      .map((p) => (
                        <div
                          className={
                            'server ' +
                            (profile && address(p) === address(profile)
                              ? 'here'
                              : '')
                          }
                          key={p.id}
                        >
                          <button onClick={() => add(p)} title={address(p)}>
                            <Server />
                            <span>
                              {p.name}
                              <small>{address(p)}</small>
                            </span>
                          </button>
                          <Icon title="Editar conexión" onClick={() => edit(p)}>
                            <Pencil />
                          </Icon>
                        </div>
                      ))}
                </div>
              ))}
            </div>
            <div className="bottom">
              <button onClick={() => upload.current.click()}>
                <FileInput /> Importar perfiles
              </button>
              <button onClick={() => prefs(true)}>
                <Settings2 /> Preferencias <kbd>{shortcut},</kbd>
              </button>
            </div>
          </aside>
        )}
        <section className="workspace">
          <div className="body">
            <div className="terminals">
              {tabs.map((t) => (
                <div
                  className="panes"
                  key={t.id}
                  style={{ display: current === t.id ? 'flex' : 'none' }}
                >
                  {t.panes.map((p) => (
                    <div
                      className={
                        'pane ' + (t.active === p.id ? 'selected' : '')
                      }
                      key={p.id}
                    >
                      {t.panes.length > 1 && (
                        <header onClick={() => patch(t, { active: p.id })}>
                          <Terminal />
                          {label(p)}
                          <span className="grow" />
                          <Icon
                            title="Cerrar panel"
                            onClick={(e) => {
                              e.stopPropagation()
                              close(t, p.id)
                            }}
                          >
                            <X />
                          </Icon>
                        </header>
                      )}
                      <Shell
                        pane={p}
                        font={font}
                        theme={theme}
                        selected={p.id === id}
                        shown={current === t.id}
                        onFocus={() => {
                          if (t.active !== p.id) patch(t, { active: p.id })
                        }}
                        onExit={(n, c) => {
                          closeBrowser(n)
                          exit((o) => ({ ...o, [n]: c }))
                        }}
                        onSize={(n, s) => dimensions((o) => ({ ...o, [n]: s }))}
                        notify={notify}
                      />
                      {codes[p.id] != null && (
                        <div className="ended">
                          Sesión finalizada · {codes[p.id]}
                          <button onClick={() => reconnect(t, p)}>
                            <RotateCw /> Reiniciar
                          </button>
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              ))}
              {finder && (
                <div className="find">
                  <Search />
                  <input
                    autoFocus
                    className={!match ? 'miss' : ''}
                    placeholder="Buscar texto"
                    value={query}
                    onChange={(e) => seek(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') seek(query, e.shiftKey)
                    }}
                  />
                  <Icon title="Anterior" onClick={() => seek(query, true)}>
                    <ArrowUp />
                  </Icon>
                  <Icon title="Siguiente" onClick={() => seek(query)}>
                    <ArrowDown />
                  </Icon>
                  <Icon title="Cerrar" onClick={hideFind}>
                    <X />
                  </Icon>
                </div>
              )}
            </div>
            {Object.entries(browsers).map(([key, panel]) => (
              <Files
                key={panel.view}
                id={Number(key)}
                panel={panel}
                shown={Number(key) === id}
                notify={notify}
                close={() => closeBrowser(Number(key))}
              />
            ))}
          </div>
          <div className="status">
            <i className={codes[id] != null ? 'off' : ''} />
            {codes[id] != null
              ? 'Finalizada'
              : profile
                ? 'SSH'
                : windows
                  ? 'PowerShell'
                  : pc
                    ? 'Local'
                    : 'zsh'}
            <span className="sep" />
            <span className="address">{address(profile)}</span>
            {profile?.tunnel && (
              <>
                <Network />:{profile.tunnel.local}
              </>
            )}
            {profile && (
              <button onClick={toggleBrowser}>
                <FolderOpen />
                SFTP
              </button>
            )}
            <span className="grow" />
            <UpdateNotice updates={updates} open={() => prefs(true)} />
            <span>{sizes[id]}</span>
            <span className="sep" />
            UTF-8
            <Icon
              title={'Preferencias y atajos  ' + shortcut + ','}
              onClick={() => prefs(true)}
            >
              <Command />
            </Icon>
          </div>
        </section>
      </main>
      {editor && (
        <Editor
          initial={editor}
          groups={[...new Set(profiles.map((p) => p.group).filter(Boolean))]}
          connect={add}
          refresh={refresh}
          close={closeModal}
        />
      )}
      {settings && (
        <Settings
          updates={updates}
          font={font}
          theme={theme}
          change={change}
          close={closeModal}
          importFile={() => upload.current.click()}
        />
      )}
      {msg && (
        <button className="toast" onClick={() => setMsg('')}>
          {msg}
          <X />
        </button>
      )}
    </div>
  )
}
createRoot(document.getElementById('root')).render(<App />)
