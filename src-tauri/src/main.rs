#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(unix)]
mod askpass;
mod conflict;
mod credentials;
mod editing;
mod files;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod lifecycle;
#[cfg(unix)]
mod lifecycle;
mod local;
mod remote;
mod transfer;
mod updates;
use base64::{engine::general_purpose::STANDARD, Engine};
use lifecycle::Sessions;
#[cfg(unix)]
use lifecycle::{ControlDir, Session};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};
use tauri::{ipc::Channel, Manager, State};
use uuid::Uuid;
type Res<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(Clone, Deserialize, Serialize, Debug, Default)]
#[serde(default)]
struct Profile {
    id: String,
    name: String,
    host: String,
    user: String,
    port: Option<u16>,
    key: String,
    group: String,
    tunnel: Option<Tunnel>,
    saved: bool,
}
#[derive(Clone, Deserialize, Serialize, Debug)]
struct Tunnel {
    local: u16,
    host: String,
    remote: u16,
}
fn host_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 256
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_:".contains(&c))
}
impl Profile {
    fn validate(&self) -> Res<()> {
        if !host_ok(&self.host) || self.port == Some(0) {
            return Err("Revisa el host y el puerto.".into());
        }
        if !self.user.is_empty() && (!host_ok(&self.user) || self.user.contains(':')) {
            return Err("Usuario SSH inválido.".into());
        }
        if let Some(t) = &self.tunnel {
            if !host_ok(&t.host) || t.local == 0 || t.remote == 0 {
                return Err("Revisa los datos del túnel.".into());
            }
        }
        if self.key.contains(['\n', '\r', '\0'])
            || (!self.key.is_empty()
                && !std::path::Path::new(&self.key).is_absolute()
                && !self.key.starts_with("~/"))
        {
            return Err("Elige una ruta de clave válida.".into());
        }
        Ok(())
    }
    #[cfg(unix)]
    fn args(&self, socket: &str) -> Res<Vec<String>> {
        self.validate()?;
        let mut args = [
            "-tt",
            "-M",
            "-S",
            socket,
            "-o",
            "ControlPersist=no",
            "-o",
            "ServerAliveInterval=30",
            "-o",
            "ConnectTimeout=15",
            "-o",
            "ExitOnForwardFailure=yes",
        ]
        .map(String::from)
        .to_vec();
        #[cfg(target_os = "macos")]
        args.extend(["-o".into(), "UseKeychain=yes".into()]);
        if let Some(p) = self.port {
            args.extend(["-p".into(), p.to_string()])
        }
        if !self.user.is_empty() {
            args.extend(["-l".into(), self.user.clone()])
        }
        if !self.key.is_empty() {
            args.extend(["-i".into(), self.key.clone()])
        }
        if let Some(t) = &self.tunnel {
            let target = if t.host.contains(':') {
                format!("[{}]", t.host)
            } else {
                t.host.to_owned()
            };
            args.extend([
                "-L".into(),
                format!("127.0.0.1:{}:{}:{}", t.local, target, t.remote),
            ])
        }
        args.extend(["--".into(), self.host.clone()]);
        Ok(args)
    }
}
struct Db(Mutex<Connection>);
#[tauri::command]
fn profiles(db: State<Db>) -> Res<Vec<Profile>> {
    let con = db.0.lock().map_err(err)?;
    let mut q = con
        .prepare("SELECT body FROM profiles ORDER BY name COLLATE NOCASE")
        .map_err(err)?;
    let mut all = vec![];
    for row in q.query_map([], |r| r.get::<_, String>(0)).map_err(err)? {
        all.push(serde_json::from_str(&row.map_err(err)?).map_err(err)?)
    }
    Ok(all)
}
fn persist(con: &mut Connection, items: Vec<Profile>) -> Res<()> {
    let tx = con.transaction().map_err(err)?;
    for mut p in items {
        p.validate()?;
        p.id = Uuid::new_v4().to_string();
        p.saved = false;
        if p.name.trim().is_empty() {
            p.name = p.host.clone()
        }
        tx.execute(
            "INSERT OR REPLACE INTO profiles VALUES (?1,?2,?3)",
            params![p.id, p.name, serde_json::to_string(&p).map_err(err)?],
        )
        .map_err(err)?;
    }
    tx.commit().map_err(err)
}
#[tauri::command]
fn store(db: State<Db>, items: Vec<Profile>) -> Res<()> {
    let mut con = db.0.lock().map_err(err)?;
    persist(&mut con, items)
}
fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(2, 1000),
        rows: rows.clamp(1, 600),
        pixel_width: 0,
        pixel_height: 0,
    }
}
#[cfg(unix)]
#[tauri::command]
async fn start(
    db: State<'_, Db>,
    once: Option<String>,
    state: State<'_, Sessions>,
    id: u32,
    profile: Option<Profile>,
    cols: u16,
    rows: u16,
    output: Channel<String>,
) -> Res<()> {
    let sessions = state.inner().clone();
    let home = std::env::var("HOME").map_err(err)?;
    let pair = native_pty_system().openpty(size(cols, rows)).map_err(err)?;
    let mut socket = None;
    let mut control = None;
    let mut broker = None;
    let mut cmd = if let Some(p) = profile {
        p.validate()?;
        let value = {
            let con = db.0.lock().map_err(err)?;
            credentials::for_session(&con, &p, once)?
        };
        let dir = format!("/tmp/puerto-{}", Uuid::new_v4());
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(err)?;
        let path = format!("{dir}/s");
        control = Some(ControlDir(dir));
        let mut c = CommandBuilder::new("/usr/bin/ssh");
        if let Some(secret) = value {
            broker = Some(askpass::Broker::prepare(
                &mut c,
                &path,
                secret,
                std::env::current_exe().map_err(err)?,
            )?);
        }
        c.args(p.args(&path)?);
        socket = Some(path);
        c
    } else {
        #[cfg(target_os = "macos")]
        let shell = PathBuf::from("/bin/zsh");
        #[cfg(target_os = "linux")]
        let shell = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
            .unwrap_or_else(|| PathBuf::from("/bin/bash"));
        let mut c = CommandBuilder::new(shell);
        c.arg("-l");
        c
    };
    cmd.cwd(home);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "Puerto");
    if std::env::var_os("LANG").is_none() {
        cmd.env(
            "LANG",
            if cfg!(target_os = "linux") {
                "C.UTF-8"
            } else {
                "en_US.UTF-8"
            },
        );
    }
    let mut reader = pair.master.try_clone_reader().map_err(err)?;
    let mut writer = pair.master.take_writer().map_err(err)?;
    let mut registry = sessions.0.lock().map_err(err)?;
    if sessions.shutting_down() || registry.contains_key(&id) {
        return Err("Sesión no disponible.".into());
    }
    let child = pair.slave.spawn_command(cmd).map_err(err)?;
    drop(pair.slave);
    if let (Some(b), Some(pid)) = (broker, child.process_id()) {
        b.serve(pid)
    }
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Vec<u8>>(256);
    let (stop, stopped) = std::sync::mpsc::channel();
    registry.insert(
        id,
        Session {
            master: pair.master,
            writer: sender,
            stop,
            closing: false,
            browser: None,
            socket,
        },
    );
    drop(registry);
    thread::spawn(move || {
        for data in receiver {
            if writer.write_all(&data).is_err() {
                break;
            }
        }
    });
    let client = output.clone();
    let owner = sessions.clone();
    let reader_thread = thread::spawn(move || {
        let mut buf = [0; 16384];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if client.send(STANDARD.encode(&buf[..n])).is_err() {
                        owner.stop(id);
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    thread::spawn(move || {
        let code = sessions.supervise(id, stopped, child, control);
        let _ = reader_thread.join();
        let _ = output.send(format!("!{code}"));
    });
    Ok(())
}
#[cfg(windows)]
#[tauri::command]
async fn start(
    app: tauri::AppHandle,
    db: State<'_, Db>,
    once: Option<String>,
    state: State<'_, Sessions>,
    id: u32,
    profile: Option<Profile>,
    cols: u16,
    rows: u16,
    output: Channel<String>,
) -> Res<()> {
    let value = if let Some(p) = &profile {
        p.validate()?;
        let con = db.0.lock().map_err(err)?;
        credentials::for_session(&con, p, once)?
    } else {
        None
    };
    state
        .inner()
        .start(app, id, profile, value, size(cols, rows), output)
}
#[tauri::command]
fn input(state: State<Sessions>, id: u32, data: String) -> Res<()> {
    let map = state.0.lock().map_err(err)?;
    if let Some(s) = map.get(&id) {
        #[cfg(unix)]
        s.writer.try_send(data.into_bytes()).map_err(err)?;
        #[cfg(windows)]
        s.write(data)?;
    }
    Ok(())
}
#[tauri::command]
fn resize(state: State<Sessions>, id: u32, cols: u16, rows: u16) -> Res<()> {
    if let Some(s) = state.0.lock().map_err(err)?.get(&id) {
        #[cfg(unix)]
        s.master.resize(size(cols, rows)).map_err(err)?;
        #[cfg(windows)]
        s.resize(size(cols, rows))?;
    }
    Ok(())
}
#[tauri::command]
fn stop(state: State<Sessions>, id: u32) {
    state.stop(id)
}
#[tauri::command]
async fn identity(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    app.dialog()
        .file()
        .set_title("Selecciona la clave privada")
        .blocking_pick_file()
        .map(|p| p.to_string())
}
fn init_db(con: &Connection) -> rusqlite::Result<()> {
    con.execute_batch("CREATE TABLE IF NOT EXISTS profiles (id TEXT PRIMARY KEY,name TEXT NOT NULL,body TEXT NOT NULL)")
}
// Synchronous Tauri commands run on the GTK main thread.
#[cfg(target_os = "linux")]
#[tauri::command]
fn terminal_clipboard(text: Option<String>) -> Option<String> {
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    if let Some(s) = text {
        clipboard.set_text(&s);
        clipboard.store();
        None
    } else {
        clipboard.wait_for_text().map(|s| s.to_string())
    }
}
fn main() {
    #[cfg(unix)]
    askpass::handle();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Sessions::default())
        .manage(updates::Updates::default())
        .manage(editing::Edits::default());
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|a| {
        use tauri::menu::{Menu, PredefinedMenuItem as Pre, Submenu};
        let app = Submenu::with_items(
            a,
            "Puerto",
            true,
            &[
                &Pre::about(
                    a,
                    Some("Acerca de Puerto"),
                    Some(tauri::menu::AboutMetadata {
                        credits: Some(
                            "by sp001\nBasado en Electerm · Licencia MIT\n© ZHAO Xudong, desde 2017"
                                .into(),
                        ),
                        ..Default::default()
                    }),
                )?,
                &Pre::separator(a)?,
                &Pre::hide(a, Some("Ocultar Puerto"))?,
                &Pre::quit(a, Some("Salir de Puerto"))?,
            ],
        )?;
        let edit = Submenu::with_items(
            a,
            "Edición",
            true,
            &[
                &Pre::undo(a, Some("Deshacer"))?,
                &Pre::redo(a, Some("Rehacer"))?,
                &Pre::separator(a)?,
                &Pre::cut(a, Some("Cortar"))?,
                &Pre::copy(a, Some("Copiar"))?,
                &Pre::paste(a, Some("Pegar"))?,
                &Pre::select_all(a, Some("Seleccionar todo"))?,
            ],
        )?;
        let window = Submenu::with_items(
            a,
            "Ventana",
            true,
            &[
                &Pre::minimize(a, Some("Minimizar"))?,
                &Pre::maximize(a, Some("Ampliar"))?,
                &Pre::fullscreen(a, Some("Pantalla completa"))?,
            ],
        )?;
        Menu::with_items(a, &[&app, &edit, &window])
    });
    builder
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            local::directory().recursive(true).create(&dir)?;
            let con = Connection::open(dir.join("puerto.sqlite3"))?;
            init_db(&con)?;
            app.manage(Db(Mutex::new(con)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start,
            input,
            stop,
            resize,
            updates::check_update,
            updates::download_update,
            updates::install_update,
            updates::show_update,
            profiles,
            store,
            credentials::save_host,
            credentials::remove,
            identity,
            #[cfg(target_os = "linux")]
            terminal_clipboard,
            files::open_files,
            files::close_files,
            files::list,
            files::name_item,
            files::transfer_action,
            conflict::resolve_conflict,
            files::paste::paste_files,
            files::upload,
            files::download,
            files::delete_files,
            editing::edit_file,
            editing::edit_list,
            editing::edit_action
        ])
        .build(tauri::generate_context!())
        .expect("Puerto")
        .run(|app, event| {
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. }
                    | tauri::RunEvent::Exit
                    | tauri::RunEvent::WindowEvent {
                        event: tauri::WindowEvent::CloseRequested { .. }
                            | tauri::WindowEvent::Destroyed,
                        ..
                    }
            ) {
                app.state::<Sessions>().shutdown();
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn ssh_arguments() {
        let mut p = Profile {
            host: "servidor".into(),
            tunnel: Some(Tunnel {
                host: "localhost".into(),
                local: 8123,
                remote: 80,
            }),
            ..Profile::default()
        };
        let args = p.args("/tmp/test").unwrap();
        assert!(args.contains(&"127.0.0.1:8123:localhost:80".to_owned()));
        assert!(!args.contains(&"-p".to_string()));
        assert_eq!(
            args.iter().any(|s| s == "UseKeychain=yes"),
            cfg!(target_os = "macos")
        );
        for invalid in ["-option", "bad host", "remote\n", "test;exit"] {
            p.host = invalid.into();
            assert!(p.validate().is_err());
        }
    }
    #[test]
    fn db_transaction() {
        let mut c = Connection::open_in_memory().unwrap();
        init_db(&c).unwrap();
        let p = Profile {
            host: "example".into(),
            ..Profile::default()
        };
        assert!(persist(&mut c, vec![p.clone(), Profile::default()]).is_err());
        persist(&mut c, vec![p]).unwrap();
        assert_eq!(
            c.query_row("SELECT count(*) FROM profiles", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}
