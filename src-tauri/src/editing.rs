use super::*;
use crate::remote::{join, Hash, Remote};
use sha2::{Digest, Sha256};
use std::{os::unix::fs::MetadataExt, path::Path, time::Duration};
use tauri::Emitter;
use tauri_plugin_dialog::DialogExt;
use tokio::{fs::File, io::AsyncReadExt};

#[derive(Clone, Serialize)]
pub struct Edit {
    token: String,
    id: u32,
    path: String,
    local: PathBuf,
    status: String,
    error: String,
}
#[derive(Clone, Default)]
pub struct Edits(Arc<Mutex<HashMap<String, Edit>>>);
impl Edits {
    pub fn active(&self, id: u32, path: &str) -> bool {
        self.0.lock().unwrap().values().any(|e| {
            e.id == id
                && (e.path == path
                    || e.path
                        .strip_prefix(path)
                        .is_some_and(|tail| tail.starts_with('/')))
        })
    }
    fn change(&self, token: &str, status: &str, message: &str) -> Option<Edit> {
        let mut edits = self.0.lock().unwrap();
        let e = edits.get_mut(token)?;
        e.status = status.into();
        e.error = message.into();
        Some(e.clone())
    }
    fn insert(&self, e: Edit) -> Res<()> {
        let mut edits = self.0.lock().map_err(err)?;
        if edits.values().any(|v| v.id == e.id && v.path == e.path) {
            return Err("El archivo ya está en edición.".into());
        }
        edits.insert(e.token.clone(), e);
        Ok(())
    }
}
#[tauri::command]
pub fn edit_list(edits: State<Edits>, id: u32) -> Vec<Edit> {
    edits
        .0
        .lock()
        .unwrap()
        .values()
        .filter(|v| v.id == id)
        .cloned()
        .collect()
}
#[tauri::command]
pub fn edit_action(edits: State<Edits>, token: String, action: String) -> Res<()> {
    let mut map = edits.0.lock().map_err(err)?;
    let e = map.get_mut(&token).ok_or("La edición ya terminó.")?;
    match action.as_str() {
        "retry" if e.status == "error" => {
            e.status = "retry".into();
            e.error.clear();
        }
        "stop" if e.status != "uploading" => {
            map.remove(&token);
        }
        "reveal" => {
            let path = e.local.clone();
            drop(map);
            launch(&path, None)?;
        }
        _ => return Err("Espera a que termine la subida.".into()),
    }
    Ok(())
}
fn launch(path: &Path, editor: Option<&Path>) -> Res<()> {
    let mut cmd = std::process::Command::new("/usr/bin/open");
    if let Some(editor) = editor {
        cmd.arg("-a").arg(editor);
    } else {
        cmd.arg("-R");
    }
    let result = cmd.arg(path).output().map_err(err)?;
    if !result.status.success() {
        return Err("macOS no pudo abrir el archivo. Prueba otra aplicación.".into());
    }
    Ok(())
}
fn editor_path(app: &tauri::AppHandle, choice: &str) -> Res<Option<PathBuf>> {
    let path = match choice {
        "text" => PathBuf::from("/System/Applications/TextEdit.app"),
        "preview" => PathBuf::from("/System/Applications/Preview.app"),
        "choose" => {
            let Some(file) = app
                .dialog()
                .file()
                .set_title("Abrir con… · Elige una aplicación")
                .set_directory("/Applications")
                .add_filter("Aplicaciones", &["app"])
                .blocking_pick_file()
            else {
                return Ok(None);
            };
            file.into_path().map_err(err)?
        }
        _ => return Err("Aplicación no admitida.".into()),
    };
    if path.extension().is_none_or(|s| s != "app") || !path.join("Contents/Info.plist").is_file() {
        return Err("Elige una aplicación de macOS.".into());
    }
    Ok(Some(path))
}
#[tauri::command]
pub async fn edit_file(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    edits: State<'_, Edits>,
    id: u32,
    dir: String,
    name: String,
    editor: String,
) -> Res<bool> {
    let path = join(&dir, &name)?;
    let socket = files::socket(&state, id)?;
    let Some(editor) = editor_path(&app, &editor)? else {
        return Ok(false);
    };
    let current = edits
        .0
        .lock()
        .map_err(err)?
        .values()
        .find(|e| e.id == id && e.path == path)
        .cloned();
    if let Some(e) = current {
        launch(&e.local, Some(&editor))?;
        return Ok(true);
    }
    let remote = Remote::connect(&socket).await?;
    if !remote.can_replace() {
        return Err(
            "Este servidor no permite edición con reemplazo seguro. Puedes descargar el archivo."
                .into(),
        );
    }
    let token = Uuid::new_v4().to_string();
    let root = app
        .path()
        .app_cache_dir()
        .map_err(err)?
        .join("Ediciones")
        .join(&token);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .map_err(err)?;
    let local = root.join(&name);
    let base = remote.download(&path, &local, false).await?;
    let initial = stamp(&local)?;
    let edit = Edit {
        token: token.clone(),
        id,
        path,
        local,
        status: "watching".into(),
        error: String::new(),
    };
    edits.insert(edit.clone())?;
    if let Err(e) = launch(&edit.local, Some(&editor)) {
        edits.0.lock().unwrap().remove(&token);
        return Err(e);
    }
    let all = edits.inner().clone();
    tauri::async_runtime::spawn(watch(Some(app), all, edit, socket, base, initial));
    Ok(true)
}
type Stamp = (u64, u64, i64, i64, i64, i64);
fn stamp(path: &Path) -> Res<Stamp> {
    let m = fs::symlink_metadata(path)
        .map_err(|_| "No se encuentra la copia local. Vuelve a guardar en la misma ruta.")?;
    if !m.is_file() || m.nlink() != 1 {
        return Err("La copia local debe ser un archivo normal sin enlaces.".into());
    }
    Ok((
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}
async fn fingerprint(path: &Path) -> Res<Hash> {
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .await
        .map_err(err)?;
    let mut buf = vec![0; 128 * 1024];
    let mut hash = Sha256::new();
    loop {
        let n = file.read(&mut buf).await.map_err(err)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n])
    }
    Ok(hash.finalize().into())
}
async fn connect(socket: &str) -> Res<Remote> {
    #[cfg(test)]
    if socket == "local-fixture" {
        return Ok(Remote::local().await);
    }
    Remote::connect(socket).await
}
async fn watch(
    app: Option<tauri::AppHandle>,
    all: Edits,
    edit: Edit,
    socket: String,
    mut base: Hash,
    mut last: Stamp,
) {
    let update = |status: &str, error: &str| {
        let Some(e) = all.change(&edit.token, status, error) else {
            return false;
        };
        if let Some(app) = &app {
            let _ = app.emit("sftp-edit", &e);
        }
        true
    };
    let mut missing = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(450)).await;
        let Some(current) = all.0.lock().unwrap().get(&edit.token).cloned() else {
            break;
        };
        if let Some(app) = &app {
            if files::socket(&app.state::<Sessions>(), edit.id).as_deref() != Ok(socket.as_str()) {
                update(
                    "offline",
                    "Sesión cerrada. Los cambios posteriores quedan en la copia local.",
                );
                all.0.lock().unwrap().remove(&edit.token);
                break;
            }
        }
        if current.status == "error" {
            continue;
        }
        let now = match stamp(&edit.local) {
            Ok(m) => {
                missing = 0;
                m
            }
            Err(e) => {
                missing += 1;
                if missing >= 6 {
                    update("error", &e);
                }
                continue;
            }
        };
        if now == last && current.status != "retry" {
            continue;
        }
        // Editors may replace the inode or write a file in several passes.
        tokio::time::sleep(Duration::from_millis(650)).await;
        if stamp(&edit.local).ok() != Some(now) {
            continue;
        }
        if !update("uploading", "") {
            break;
        }
        let result: Res<Hash> = async {
            let hash = fingerprint(&edit.local).await?;
            if hash == base {
                return Ok(base);
            }
            let remote = connect(&socket).await?;
            remote
                .upload(&edit.local, &edit.path, Some((base, hash)))
                .await
        }
        .await;
        match result {
            Ok(hash) => {
                base = hash;
                last = now;
                update("saved", "");
            }
            Err(e) => {
                update("error", &e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn editor_saves_and_conflicts() {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&tmp).unwrap();
        let original = tmp.join("original [1].txt");
        let local = tmp.join("local.txt");
        let path = original.to_str().unwrap().to_string();
        fs::write(&original, "original").unwrap();
        let remote = Remote::local().await;
        let base = remote.download(&path, &local, false).await.unwrap();
        let initial = stamp(&local).unwrap();
        let all = Edits::default();
        let edit = Edit {
            token: "test".into(),
            id: 1,
            path: path.clone(),
            local: local.clone(),
            status: "watching".into(),
            error: String::new(),
        };
        all.insert(edit.clone()).unwrap();
        assert!(all.active(1, tmp.to_str().unwrap()));
        assert!(!all.active(1, &path[..path.len() - 1]));
        assert!(!all.active(2, tmp.to_str().unwrap()));
        let task = tokio::spawn(watch(
            None,
            all.clone(),
            edit,
            "local-fixture".into(),
            base,
            initial,
        ));
        let wait = |s: &'static str| {
            let state = all.clone();
            async move {
                for _ in 0..100 {
                    if state.0.lock().unwrap()["test"].status == s {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
                let map = state.0.lock().unwrap();
                panic!("Falta {s}: {} {}", map["test"].status, map["test"].error)
            }
        };
        fs::write(tmp.join("swap"), "primero").unwrap();
        fs::rename(tmp.join("swap"), &local).unwrap();
        wait("saved").await;
        assert_eq!(fs::read(&original).unwrap(), b"primero");
        fs::write(&local, "segundo").unwrap();
        for _ in 0..90 {
            if fs::read(&original).unwrap() == b"segundo" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(60)).await
        }
        assert_eq!(fs::read(&original).unwrap(), b"segundo");
        fs::write(&original, "externo").unwrap();
        fs::write(&local, "tercero").unwrap();
        wait("error").await;
        assert_eq!(fs::read(&original).unwrap(), b"externo");
        assert_eq!(fs::read(&local).unwrap(), b"tercero");
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 2);
        all.0.lock().unwrap().clear();
        task.await.unwrap();
        fs::remove_dir_all(tmp).unwrap();
    }
}
