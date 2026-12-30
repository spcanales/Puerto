use super::*;
use crate::remote::{join, leaf, Entry, Listing, Remote};
use std::path::Path;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub fn socket(state: &Sessions, id: u32) -> Res<String> {
    state
        .0
        .lock()
        .map_err(err)?
        .get(&id)
        .and_then(|s| s.socket.clone())
        .ok_or("Se cerró la sesión SSH.".into())
}
#[tauri::command]
pub async fn list(state: State<'_, Sessions>, id: u32, path: String) -> Res<Listing> {
    Remote::connect(&socket(&state, id)?)
        .await?
        .scan(&path)
        .await
}

#[derive(Serialize, Default, Debug)]
pub struct Report {
    done: usize,
    errors: Vec<String>,
}
impl Report {
    fn record(&mut self, name: &str, result: Res<()>) {
        match result {
            Ok(()) => self.done += 1,
            Err(e) => self.errors.push(format!("{name} · {e}")),
        }
    }
}
fn confirm(app: &tauri::AppHandle, title: &str, message: String, action: &str) -> bool {
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            action.into(),
            "Cancelar".into(),
        ))
        .blocking_show()
}
#[tauri::command]
pub async fn upload(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    paths: Vec<String>,
) -> Res<Report> {
    let socket = socket(&state, id)?;
    let paths = if paths.is_empty() {
        app.dialog()
            .file()
            .set_title("Subir por SFTP")
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.into_path().map_err(err))
            .collect::<Res<Vec<_>>>()?
    } else {
        paths.into_iter().map(PathBuf::from).collect()
    };
    let mut report = Report::default();
    if paths.is_empty() {
        return Ok(report);
    }
    let mut pairs = vec![];
    for local in &paths {
        let name = local
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Nombre no válido.")?;
        let dest = join(&dir, name)?;
        if app.state::<editing::Edits>().active(id, &dest) {
            return Err(format!(
                "{name} está en edición. Finaliza la sincronización antes de reemplazarlo."
            ));
        }
        pairs.push((local, dest));
    }
    if !confirm(
        &app,
        "Subir por SFTP",
        format!(
            "¿Subir a {dir}? Se reemplazarán los archivos con el mismo nombre.\n\n{}",
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        ),
        "Subir",
    ) {
        return Ok(report);
    }
    let remote = Remote::connect(&socket).await?;
    for (local, dest) in pairs {
        report.record(&dest, remote.upload(local, &dest, None).await.map(|_| ()))
    }
    Ok(report)
}
#[tauri::command]
pub async fn name_item(
    state: State<'_, Sessions>,
    edits: State<'_, editing::Edits>,
    id: u32,
    dir: String,
    item: Option<Entry>,
    name: String,
) -> Res<()> {
    if let Some(source) = &item {
        ensure_idle(&edits, id, &dir, source)?;
    }
    Remote::connect(&socket(&state, id)?)
        .await?
        .name_item(&dir, item.as_ref(), &name)
        .await
}

fn ensure_idle(edits: &editing::Edits, id: u32, dir: &str, item: &Entry) -> Res<()> {
    if edits.active(id, &join(dir, &item.name)?) {
        return Err(format!(
            "Hay una edición activa en «{}». Finalízala antes de continuar.",
            item.name
        ));
    }
    Ok(())
}

// Breadth first, with parents before children. Reverse the snapshot for deletion.
#[derive(PartialEq, Eq, Debug)]
struct Node {
    parent: String,
    entry: Entry,
}
impl Node {
    fn path(&self) -> Res<String> {
        join(&self.parent, &self.entry.name)
    }
}
async fn snapshot(remote: &Remote, dir: &str, item: &Entry) -> Res<Vec<Node>> {
    let path = join(dir, &item.name)?;
    if item.link {
        return Err("Selecciona un archivo o una carpeta, sin enlaces.".into());
    }
    remote.check_dir(dir).await?;
    remote.check_entry(&path, item).await?;
    let mut nodes = vec![Node {
        parent: dir.to_owned(),
        entry: item.clone(),
    }];
    let mut i = 0;
    while i < nodes.len() {
        if nodes[i].entry.dir {
            let parent = nodes[i].path()?;
            for entry in remote.children(&parent).await? {
                nodes.push(Node {
                    parent: parent.clone(),
                    entry,
                });
            }
        }
        i += 1;
    }
    Ok(nodes)
}

// Publish the finished folder in one operation, without replacing even an empty folder.
fn publish_dir(tmp: &Path, dest: &Path) -> Res<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(tmp.as_os_str().as_bytes()).map_err(err)?;
    let to = CString::new(dest.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: both C strings are NUL-terminated and alive for this call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}
async fn download_dir(remote: &Remote, dir: &str, item: &Entry, dest: &Path) -> Res<usize> {
    let nodes = snapshot(remote, dir, item).await?;
    let root = nodes[0].path()?;
    let tmp = dest.with_file_name(format!(".puerto-{}.part", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&tmp)
        .map_err(err)?;
    let result = async {
        let mut skipped = 0;
        for node in &nodes[1..] {
            if node.entry.link {
                skipped += 1;
                continue;
            }
            let path = node.path()?;
            let rel = Path::new(&path).strip_prefix(&root).map_err(err)?;
            let local = tmp.join(rel);
            if node.entry.dir {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&local)
                    .map_err(|e| format!("{path} · {e}"))?;
            } else {
                remote.check_dir(&node.parent).await?;
                remote.check_entry(&path, &node.entry).await?;
                remote
                    .download(&path, &local, false)
                    .await
                    .map_err(|e| format!("{path} · {e}"))?;
            }
        }
        publish_dir(&tmp, dest)?;
        Ok(skipped)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
    result
}

async fn download_into(
    remote: &Remote,
    dir: &str,
    items: &[Entry],
    dest: &Path,
    single: bool,
) -> Report {
    let mut report = Report::default();
    for item in items {
        let result = async {
            let path = join(dir, &item.name)?;
            let local = if single {
                dest.to_owned()
            } else {
                dest.join(&item.name)
            };
            if !single && local.symlink_metadata().is_ok() {
                return Err("Ya existe en la carpeta local. Se omitió.".into());
            }
            if item.dir {
                let skipped = download_dir(remote, dir, item, &local).await?;
                if skipped > 0 {
                    report.errors.push(format!(
                        "{} · Se omitieron {skipped} enlaces simbólicos.",
                        item.name
                    ));
                }
            } else {
                remote.check_dir(dir).await?;
                remote.check_entry(&path, item).await?;
                remote.download(&path, &local, single).await?;
            }
            Ok(())
        }
        .await;
        report.record(&item.name, result);
    }
    report
}
#[tauri::command]
pub async fn download(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    items: Vec<Entry>,
) -> Res<Report> {
    let socket = socket(&state, id)?;
    if items.is_empty() {
        return Ok(Report::default());
    }
    for f in &items {
        leaf(&f.name)?;
        if f.link {
            return Err("No se descargan enlaces simbólicos.".into());
        }
    }
    let single = items.len() == 1 && !items[0].dir;
    let selected = if single {
        app.dialog()
            .file()
            .set_file_name(&items[0].name)
            .blocking_save_file()
    } else {
        app.dialog()
            .file()
            .set_title("Elegir carpeta de descarga")
            .blocking_pick_folder()
    };
    let Some(file) = selected else {
        return Ok(Report::default());
    };
    let dest = file.into_path().map_err(err)?;
    let remote = Remote::connect(&socket).await?;
    Ok(download_into(&remote, &dir, &items, &dest, single).await)
}

async fn delete_snapshot(remote: &Remote, nodes: &[Node]) -> Res<()> {
    let root = nodes.first().ok_or("Selección vacía.")?;
    // Never include a new file that appeared while the confirmation was open.
    if root.entry.dir && snapshot(remote, &root.parent, &root.entry).await? != nodes {
        return Err("El contenido cambió. Revisa la carpeta antes de eliminarla.".into());
    }
    for node in nodes.iter().rev() {
        remote.remove(&node.parent, &node.entry).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn delete_files(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    edits: State<'_, editing::Edits>,
    id: u32,
    dir: String,
    items: Vec<Entry>,
) -> Res<Report> {
    let mut report = Report::default();
    if items.is_empty() {
        return Ok(report);
    }
    let remote = Remote::connect(&socket(&state, id)?).await?;
    let mut plans = Vec::new();
    for item in &items {
        ensure_idle(&edits, id, &dir, item)?;
        plans.push(snapshot(&remote, &dir, item).await?);
    }
    let mut folders = 0;
    let mut links = 0;
    let mut files = 0;
    for node in plans.iter().flatten() {
        if node.entry.dir {
            folders += 1;
        } else if node.entry.link {
            links += 1;
        } else {
            files += 1;
        }
    }
    let mut display = items
        .iter()
        .take(10)
        .map(|f| format!("{}{}", f.name, if f.dir { "/" } else { "" }))
        .collect::<Vec<_>>()
        .join("\n");
    if items.len() > 10 {
        display.push_str(&format!("\n… y {} más", items.len() - 10));
    }
    let mut message = format!("¿Eliminar de forma permanente la selección de {dir}?\n\n{display}");
    if folders > 0 {
        message.push_str(&format!("\n\nSe borrará todo el contenido, incluidos los elementos ocultos.\nCarpetas: {folders} · Archivos: {files}"));
        if links > 0 {
            message.push_str(&format!("\nEnlaces: {links}. Se conservarán sus destinos."));
        }
    }
    if !confirm(
        &app,
        "Eliminar del servidor",
        message,
        if folders > 0 {
            "Eliminar todo"
        } else {
            "Eliminar"
        },
    ) {
        return Ok(report);
    }
    for (item, plan) in items.iter().zip(&plans) {
        let result = match ensure_idle(&edits, id, &dir, item) {
            Ok(()) => delete_snapshot(&remote, plan).await,
            Err(e) => Err(e),
        };
        report.record(&item.name, result);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn selection_roundtrip() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let dest = root.join("descargas");
        fs::create_dir_all(&dest).unwrap();
        let root = root.canonicalize().unwrap();
        let dir = root.to_str().unwrap();
        let names = vec!["a*[1] ?.txt".to_string(), "á dos.pdf".to_string()];
        let content = vec![31u8; 825_100];
        for n in &names {
            fs::write(root.join(n), &content).unwrap();
        }
        fs::write(root.join("a11 x.txt"), "no tocar").unwrap();
        let remote = Remote::local().await;
        let found = remote.scan(dir).await.unwrap();
        assert_eq!(found.entries.len(), 4);
        let items: Vec<_> = found
            .entries
            .iter()
            .filter(|e| names.contains(&e.name))
            .cloned()
            .collect();
        let report = download_into(&remote, dir, &items, &dest, false).await;
        assert_eq!(report.done, 2, "{report:?}");
        for name in &names {
            assert_eq!(fs::read(dest.join(name)).unwrap(), content)
        }
        fs::write(dest.join(&names[0]), "original").unwrap();
        let skip = download_into(&remote, dir, &items, &dest, false).await;
        assert_eq!(skip.errors.len(), 2);
        assert_eq!(fs::read(dest.join(&names[0])).unwrap(), b"original");
        for item in &found.entries {
            if names.contains(&item.name) {
                remote.remove(dir, item).await.unwrap();
                assert!(!root.join(&item.name).exists())
            }
        }
        assert_eq!(fs::read(root.join("a11 x.txt")).unwrap(), b"no tocar");
        let stale = found
            .entries
            .iter()
            .find(|e| e.name == "a11 x.txt")
            .unwrap();
        fs::write(root.join("a11 x.txt"), "otra versión").unwrap();
        assert!(remote.remove(dir, stale).await.is_err());
        assert!(join(dir, "../test").is_err());
        assert!(join(dir, "..").is_err());
        fs::remove_dir_all(root).unwrap();
    }
    async fn entry(remote: &Remote, dir: &str, name: &str) -> Entry {
        remote
            .scan(dir)
            .await
            .unwrap()
            .entries
            .into_iter()
            .find(|e| e.name == name)
            .unwrap()
    }
    #[tokio::test]
    async fn folders_roundtrip() {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&tmp).unwrap();
        let root = tmp.canonicalize().unwrap();
        let dir = root.to_str().unwrap();
        let remote = Remote::local().await;
        for bad in ["", " ", ".", "..", "a/b", "../afuera", "a\nb"] {
            assert!(remote.name_item(dir, None, bad).await.is_err());
        }
        remote.name_item(dir, None, "carpeta [1]*").await.unwrap();
        remote.name_item(dir, None, "descargas").await.unwrap();
        assert!(remote.name_item(dir, None, "descargas").await.is_err());
        let folder = entry(&remote, dir, "carpeta [1]*").await;
        assert!(remote
            .name_item(dir, Some(&folder), "descargas")
            .await
            .is_err());
        remote
            .name_item(dir, Some(&folder), "Proyecto 01")
            .await
            .unwrap();
        let path = root.join("Proyecto 01");
        let sub = path.to_str().unwrap();
        fs::create_dir_all(path.join("nivel/otra/vacia")).unwrap();
        fs::write(path.join("nivel/otra/.config"), "oculto").unwrap();
        fs::write(path.join("uno"), "texto").unwrap();
        let file = entry(&remote, sub, "uno").await;
        assert!(remote.name_item(sub, Some(&file), "nivel").await.is_err());
        remote.name_item(sub, Some(&file), "dos.txt").await.unwrap();
        fs::write(root.join("suelto"), "otro").unwrap();
        let folder = entry(&remote, dir, "Proyecto 01").await;
        let other = entry(&remote, dir, "suelto").await;
        let items = [folder.clone(), other];
        let dest = root.join("descargas");
        let report = download_into(&remote, dir, &items, &dest, false).await;
        assert_eq!(report.done, 2, "{report:?}");
        assert!(report.errors.is_empty());
        assert_eq!(
            fs::read(dest.join("Proyecto 01/nivel/otra/.config")).unwrap(),
            b"oculto"
        );
        assert_eq!(
            fs::read(dest.join("Proyecto 01/dos.txt")).unwrap(),
            b"texto"
        );
        assert!(dest.join("Proyecto 01/nivel/otra/vacia").is_dir());
        assert_eq!(fs::read(dest.join("suelto")).unwrap(), b"otro");
        let skipped = download_into(&remote, dir, &items, &dest, false).await;
        assert_eq!(skipped.errors.len(), 2);
        let plan = snapshot(&remote, dir, &folder).await.unwrap();
        fs::write(path.join("nivel/nuevo"), "nuevo").unwrap();
        assert!(delete_snapshot(&remote, &plan).await.is_err());
        assert!(path.join("dos.txt").exists());
        let latest = snapshot(&remote, dir, &folder).await.unwrap();
        delete_snapshot(&remote, &latest).await.unwrap();
        assert!(!path.exists());
        assert!(root.join("suelto").is_file());
        assert!(dest.join("Proyecto 01/dos.txt").is_file());
        fs::remove_dir_all(&root).unwrap();
    }
    #[tokio::test]
    async fn links_never_traversed() {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(tmp.join("carpeta")).unwrap();
        let root = tmp.canonicalize().unwrap();
        let dir = root.to_str().unwrap();
        let remote = Remote::local().await;
        let keep = root.join("afuera");
        fs::create_dir(&keep).unwrap();
        fs::write(keep.join("archivo"), "conservar").unwrap();
        std::os::unix::fs::symlink(&keep, root.join("carpeta/enlace")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("carpeta/ciclo")).unwrap();
        let f = entry(&remote, dir, "carpeta").await;
        let plan = snapshot(&remote, dir, &f).await.unwrap();
        assert_eq!(plan.len(), 3);
        let local = root.join("copia");
        assert_eq!(download_dir(&remote, dir, &f, &local).await.unwrap(), 2);
        assert_eq!(fs::read_dir(local).unwrap().count(), 0);
        delete_snapshot(&remote, &plan).await.unwrap();
        assert!(!root.join("carpeta").exists());
        fs::create_dir(root.join("otra")).unwrap();
        fs::write(root.join("otra/archivo"), "conservar").unwrap();
        let old = entry(&remote, dir, "otra").await;
        let plan = snapshot(&remote, dir, &old).await.unwrap();
        fs::rename(root.join("otra"), root.join("backup")).unwrap();
        std::os::unix::fs::symlink(&keep, root.join("otra")).unwrap();
        assert!(delete_snapshot(&remote, &plan).await.is_err());
        assert!(remote
            .remove(&plan[1].parent, &plan[1].entry)
            .await
            .is_err());
        assert_eq!(fs::read(keep.join("archivo")).unwrap(), b"conservar");
        fs::remove_dir_all(&root).unwrap();
    }
    #[tokio::test]
    #[ignore = "Usa la sesión temporal creada por tests/sftp_local.py"]
    async fn local_ssh_channel_folders() {
        let remote = Remote::connect(&std::env::var("PUERTO_SFTP_FIXTURE").unwrap())
            .await
            .unwrap();
        let root = remote.scan(".").await.unwrap().path;
        let name = Uuid::new_v4().to_string();
        let dest = std::env::temp_dir().join(&name);
        fs::create_dir(&dest).unwrap();
        remote.name_item(&root, None, &name).await.unwrap();
        let dir = join(&root, &name).unwrap();
        remote.name_item(&dir, None, "vacia").await.unwrap();
        let sub = entry(&remote, &dir, "vacia").await;
        remote.name_item(&dir, Some(&sub), "sub").await.unwrap();
        let child = join(&dir, "sub").unwrap();
        let file = dest.join("origen");
        fs::write(&file, "palabra").unwrap();
        remote
            .upload(&file, &join(&child, ".oculto").unwrap(), None)
            .await
            .unwrap();
        let old = entry(&remote, &child, ".oculto").await;
        remote
            .name_item(&child, Some(&old), ".nuevo")
            .await
            .unwrap();
        let folder = entry(&remote, &root, &name).await;
        let r = download_into(&remote, &root, std::slice::from_ref(&folder), &dest, false).await;
        assert_eq!(r.done, 1, "{r:?}");
        assert_eq!(
            fs::read(dest.join(&name).join("sub/.nuevo")).unwrap(),
            b"palabra"
        );
        let nodes = snapshot(&remote, &root, &folder).await.unwrap();
        delete_snapshot(&remote, &nodes).await.unwrap();
        assert!(!remote
            .scan(&root)
            .await
            .unwrap()
            .entries
            .iter()
            .any(|e| e.name == name));
        fs::remove_dir_all(dest).unwrap();
    }
}
