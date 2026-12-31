pub mod paste;
use super::*;
use crate::conflict::{local_info, Batch, Resolution};
use crate::remote::{join, leaf, Browser, Entry, Listing, Remote};
use std::path::Path;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

#[tauri::command]
pub fn open_files(
    state: State<Sessions>,
    edits: State<editing::Edits>,
    id: u32,
    view: String,
) -> Res<()> {
    let mut map = state.0.lock().map_err(err)?;
    let session = map
        .get_mut(&id)
        .filter(|s| !s.closing)
        .ok_or("Sesión no disponible.")?;
    let socket = session.socket.clone().ok_or("No hay una sesión SSH.")?;
    if let Some(old) = session.browser.take() {
        old.close();
        edits.end(id);
    }
    session.browser = Some(Browser::new(view, socket));
    Ok(())
}
pub fn browser(state: &Sessions, id: u32, view: &str) -> Res<Browser> {
    state
        .0
        .lock()
        .map_err(err)?
        .get(&id)
        .filter(|s| !s.closing)
        .and_then(|s| s.browser.as_ref())
        .filter(|b| b.token == view)
        .cloned()
        .ok_or("Se cerró el explorador SFTP.".into())
}
#[tauri::command]
pub async fn close_files(
    state: State<'_, Sessions>,
    edits: State<'_, editing::Edits>,
    id: u32,
    view: String,
) -> Res<()> {
    let browser = {
        let mut map = state.0.lock().map_err(err)?;
        let Some(session) = map.get_mut(&id) else {
            return Ok(());
        };
        if session.browser.as_ref().is_none_or(|b| b.token != view) {
            return Ok(());
        }
        let browser = session.browser.as_ref().unwrap().clone();
        browser.cancel();
        edits.end(id);
        browser
    };
    tauri::async_runtime::spawn_blocking(move || browser.close())
        .await
        .map_err(err)
}
#[tauri::command]
pub async fn list(state: State<'_, Sessions>, id: u32, view: String, path: String) -> Res<Listing> {
    browser(&state, id, &view)?
        .connect()
        .await?
        .scan(&path)
        .await
}
#[tauri::command]
pub fn transfer_action(
    state: State<Sessions>,
    id: u32,
    view: String,
    transfer_id: String,
    action: String,
) -> Res<()> {
    browser(&state, id, &view)?
        .transfers
        .action(&transfer_id, &action)
}

#[derive(Serialize, Default, Debug)]
pub struct Report {
    pub cancelled: bool,
    done: usize,
    pub skipped: usize,
    errors: Vec<String>,
}
impl Report {
    pub fn record(&mut self, name: &str, result: Res<()>) {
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
    view: String,
    dir: String,
    paths: Vec<String>,
    folders: bool,
    transfer_id: String,
    progress: Channel<transfer::Update>,
) -> Res<Report> {
    let browser = browser(&state, id, &view)?;
    let paths = if paths.is_empty() {
        let picker_app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let picker = picker_app.dialog().file().set_title("Subir por SFTP");
            let selected = if folders {
                picker.blocking_pick_folders()
            } else {
                picker.blocking_pick_files()
            };
            selected
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.into_path().map_err(err))
                .collect::<Res<Vec<_>>>()
        })
        .await
        .map_err(err)??
    } else {
        paths.into_iter().map(PathBuf::from).collect()
    };
    if paths.is_empty() {
        return Ok(Report::default());
    }
    let ticket = browser.transfers.start(transfer_id)?;
    browser.check()?;
    let control = ticket.control.clone();
    let name = paths[0]
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    progress
        .send(transfer::Update {
            name,
            ..Default::default()
        })
        .map_err(err)?;
    let _sources = transfer::local_paths(&paths, false)?;
    let scan = browser.clone();
    let parent = dir.clone();
    let plan = tauri::async_runtime::spawn_blocking(move || {
        transfer::Plan::read(
            || {
                scan.check()?;
                control.scan_checkpoint()
            },
            &parent,
            paths,
        )
    })
    .await
    .map_err(err)?;
    if ticket.control.checkpoint().await.is_err() {
        return Ok(Report {
            cancelled: true,
            ..Default::default()
        });
    }
    let plan = plan?;
    let _destinations = browser
        .transfers
        .paths
        .reserve(plan.roots.iter().map(PathBuf::from).collect(), true)?;
    let edits = app.state::<editing::Edits>().inner().clone();
    for root in &plan.roots {
        if edits.active(id, root) {
            return Err(format!(
                "Hay una edición activa en {root}. Finalízala antes de subir."
            ));
        }
    }
    browser.check()?;
    let message = plan.message(&dir);
    if !tauri::async_runtime::spawn_blocking(move || {
        confirm(&app, "Subir por SFTP", message, "Subir")
    })
    .await
    .map_err(err)?
    {
        return Ok(Report::default());
    }
    let Some(_slot) = ticket.acquire(&progress, &plan.roots[0]).await? else {
        return Ok(Report {
            cancelled: true,
            ..Default::default()
        });
    };
    progress
        .send(transfer::Update {
            name: plan.roots[0].clone(),
            ..Default::default()
        })
        .map_err(err)?;
    let remote = browser.connect().await?.controlled(&ticket);
    Ok(plan.send(&remote, Some(progress), &edits, id).await)
}
#[tauri::command]
pub async fn name_item(
    state: State<'_, Sessions>,
    edits: State<'_, editing::Edits>,
    id: u32,
    view: String,
    dir: String,
    item: Option<Entry>,
    name: String,
) -> Res<()> {
    let browser = browser(&state, id, &view)?;
    let mut paths = vec![PathBuf::from(join(&dir, &name)?)];
    if let Some(source) = &item {
        paths.push(PathBuf::from(join(&dir, &source.name)?));
        ensure_idle(&edits, id, &dir, source)?;
    }
    let _change = browser.transfers.paths.reserve(paths, true)?;
    browser
        .connect()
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
        remote.checkpoint().await?;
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
#[cfg(unix)]
fn publish_dir(tmp: &Path, dest: &Path) -> Res<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(tmp.as_os_str().as_bytes()).map_err(err)?;
    let to = CString::new(dest.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: both C strings are NUL-terminated and alive for this call.
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}
#[cfg(windows)]
fn publish_dir(tmp: &Path, dest: &Path) -> Res<()> {
    local::move_new(tmp, dest)
}
fn local_path(node: &Node, root: &Path, dest: &Path) -> Res<PathBuf> {
    Ok(dest.join(Path::new(&node.path()?).strip_prefix(root).map_err(err)?))
}

// The picker returns a canonical base. Never follow a link introduced in a merged tree.
fn check_parent(path: &Path) -> Res<()> {
    let parent = path.parent().ok_or("Falta la carpeta de descarga.")?;
    if parent.canonicalize().map_err(err)? != parent {
        return Err("La carpeta de descarga cambió o contiene un enlace.".into());
    }
    Ok(())
}

async fn download_file(
    remote: &Remote,
    node: &Node,
    local: &Path,
    root: bool,
    batch: &mut Batch,
    report: &mut Report,
) -> Res<()> {
    let path = node.path()?;
    remote.progress.begin(&path);
    check_parent(local)?;
    let mut target = local;
    let mut old = local_info(local)?;
    let resolution;
    if let Some(info) = &old {
        let size = info.is_file().then(|| info.len());
        resolution = batch
            .resolve(remote, local, node.entry.bytes, size, root)
            .await?;
        match &resolution {
            Resolution::Skip => {
                report.skipped += 1;
                remote.progress.skip(node.entry.bytes);
                return Ok(());
            }
            Resolution::Overwrite => (),
            Resolution::Rename(name, _guard) => {
                target = name;
                old = None;
            }
        }
    }
    remote.check_dir(&node.parent).await?;
    remote.check_entry(&path, &node.entry).await?;
    check_parent(target)?;
    remote.download_checked(&path, target, old.as_ref()).await?;
    if root {
        report.done += 1;
    }
    remote.progress.finish();
    Ok(())
}

async fn download_dir(
    remote: &Remote,
    nodes: &[Node],
    dest: &Path,
    batch: &mut Batch,
    report: &mut Report,
) -> Res<usize> {
    let root = PathBuf::from(nodes[0].path()?);
    check_parent(dest)?;
    let staging = match local_info(dest)? {
        Some(info) if info.is_dir() && !local::reparse(&info) => None,
        Some(_) => return Err("El destino no es una carpeta normal.".into()),
        None => {
            let tmp = dest.with_file_name(format!(".puerto-{}.part", Uuid::new_v4()));
            local::directory().create(&tmp).map_err(err)?;
            Some(tmp)
        }
    };
    let base = staging.as_deref().unwrap_or(dest);
    let result = async {
        let mut links = 0;
        for node in &nodes[1..] {
            if node.entry.link {
                links += 1;
                continue;
            }
            remote.checkpoint().await?;
            let path = node.path()?;
            local::valid_name(&node.entry.name)?;
            let local = local_path(node, &root, base)?;
            if node.entry.dir {
                remote.progress.begin(&path);
                check_parent(&local)?;
                match local_info(&local)? {
                    Some(info) if info.is_dir() && !local::reparse(&info) => (),
                    Some(_) => {
                        return Err(format!("{path} · El destino no es una carpeta normal."))
                    }
                    None => local::directory()
                        .create(&local)
                        .map_err(|e| format!("{path} · {e}"))?,
                }
                remote.progress.finish();
            } else {
                download_file(remote, node, &local, false, batch, report)
                    .await
                    .map_err(|e| format!("{path} · {e}"))?;
            }
        }
        remote.checkpoint().await?;
        if let Some(tmp) = &staging {
            publish_dir(tmp, dest)?;
        }
        Ok(links)
    }
    .await;
    if let (Err(_), Some(tmp)) = (&result, staging) {
        let _ = tokio::fs::remove_dir_all(tmp).await;
    }
    result
}

#[cfg(all(test, windows))]
pub(crate) async fn verify_windows_tree(a: &Remote, b: &Remote, dir: &str, root: &Path) {
    let src = root.join("Pruebas con ñ");
    fs::create_dir_all(src.join("nivel/vacía")).unwrap();
    fs::write(src.join("nivel/.config"), b"contenido").unwrap();
    let plan = transfer::Plan::read(|| Ok(()), dir, vec![src]).unwrap();
    let sent = plan.send(a, None, &editing::Edits::default(), 1).await;
    assert!(sent.errors.is_empty(), "{:?}", sent.errors);
    let entries = b.scan(dir).await.unwrap().entries;
    let item = entries
        .into_iter()
        .find(|e| e.name == "Pruebas con ñ")
        .unwrap();
    let dest = root.join("Descargas");
    fs::create_dir(&dest).unwrap();
    let received = download_into(b, dir, &[item], &dest).await;
    assert!(received.errors.is_empty(), "{:?}", received.errors);
    let nested = dest.join("Pruebas con ñ/nivel");
    assert!(nested.join("vacía").is_dir());
    assert_eq!(fs::read(nested.join(".config")).unwrap(), b"contenido");
}

#[cfg(test)]
async fn download_into(remote: &Remote, dir: &str, items: &[Entry], dest: &Path) -> Report {
    download_batch(remote, dir, items, &dest.canonicalize().unwrap(), None).await
}
async fn download_batch(
    remote: &Remote,
    dir: &str,
    items: &[Entry],
    dest: &Path,
    tx: Option<Channel<transfer::Update>>,
) -> Report {
    let mut report = Report::default();
    let mut plans = vec![];
    let mut paths = Vec::new();
    let mut bytes = 0u64;
    let mut count = 0;
    for item in items {
        if remote.checkpoint().await.is_err() {
            report.cancelled = true;
            return report;
        }
        if let Err(e) = local::valid_name(&item.name) {
            report.record(&item.name, Err(e));
            continue;
        }
        let local = dest.join(&item.name);
        match snapshot(remote, dir, item).await {
            Ok(nodes) => {
                let root = PathBuf::from(dir).join(&item.name);
                for node in &nodes {
                    if let Ok(path) = local_path(node, &root, &local) {
                        paths.push(path);
                    }
                    if !node.entry.link {
                        count += 1;
                        if !node.entry.dir {
                            bytes = bytes.saturating_add(node.entry.bytes);
                        }
                    }
                }
                plans.push((item, local, nodes))
            }
            Err(_) if remote.cancelled() => {
                report.cancelled = true;
                return report;
            }
            Err(e) => report.record(&item.name, Err(e)),
        }
    }
    let mut batch = Batch::new(false, paths.into_iter());
    remote.progress.start(tx, bytes, count);
    for (item, local, nodes) in plans {
        if remote.checkpoint().await.is_err() {
            report.cancelled = true;
            break;
        }
        let result = if item.dir {
            remote.progress.begin(&local.to_string_lossy());
            download_dir(remote, &nodes, &local, &mut batch, &mut report)
                .await
                .map(|links| {
                    if links > 0 {
                        report.errors.push(format!(
                            "{} · Se omitieron {links} enlaces simbólicos.",
                            item.name
                        ));
                    }
                    report.done += 1;
                    remote.progress.finish();
                })
        } else {
            download_file(remote, &nodes[0], &local, true, &mut batch, &mut report).await
        };
        if let Err(e) = result {
            if remote.cancelled() {
                report.cancelled = true;
                break;
            }
            report.record(&item.name, Err(e));
        }
    }
    report
}
#[tauri::command]
pub async fn download(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    view: String,
    dir: String,
    items: Vec<Entry>,
    transfer_id: String,
    progress: Channel<transfer::Update>,
) -> Res<Report> {
    let browser = browser(&state, id, &view)?;
    if items.is_empty() {
        return Ok(Report::default());
    }
    for f in &items {
        leaf(&f.name)?;
        local::valid_name(&f.name)?;
        if f.link {
            return Err("No se descargan enlaces simbólicos.".into());
        }
    }
    // The native Save panel asks to replace before Puerto can offer all three choices.
    let selected = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Elegir carpeta de descarga")
            .blocking_pick_folder()
    })
    .await
    .map_err(err)?;
    let Some(file) = selected else {
        return Ok(Report::default());
    };
    let dest = file.into_path().map_err(err)?.canonicalize().map_err(err)?;
    let ticket = browser.transfers.start(transfer_id)?;
    browser.check()?;
    let sources = remote_paths(&dir, &items)?;
    let name = sources[0].to_string_lossy().into_owned();
    let _sources = browser.transfers.paths.reserve(sources, false)?;
    let targets: Vec<_> = items.iter().map(|item| dest.join(&item.name)).collect();
    let _targets = transfer::local_paths(&targets, true)?;
    let Some(_slot) = ticket.acquire(&progress, &name).await? else {
        return Ok(Report {
            cancelled: true,
            ..Default::default()
        });
    };
    progress
        .send(transfer::Update {
            name,
            ..Default::default()
        })
        .map_err(err)?;
    let remote = browser.connect().await?.controlled(&ticket);
    Ok(download_batch(&remote, &dir, &items, &dest, Some(progress)).await)
}

fn remote_paths(dir: &str, items: &[Entry]) -> Res<Vec<PathBuf>> {
    items
        .iter()
        .map(|f| join(dir, &f.name).map(PathBuf::from))
        .collect()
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
    view: String,
    dir: String,
    items: Vec<Entry>,
) -> Res<Report> {
    let mut report = Report::default();
    if items.is_empty() {
        return Ok(report);
    }
    let browser = browser(&state, id, &view)?;
    let _change = browser
        .transfers
        .paths
        .reserve(remote_paths(&dir, &items)?, true)?;
    let remote = browser.connect().await?;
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
    remote.checkpoint().await?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn selection_roundtrip() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let dest = root.join("descargas");
        fs::create_dir_all(&dest).unwrap();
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
        let report = download_into(&remote, dir, &items, &dest).await;
        assert_eq!(report.done, 2, "{report:?}");
        for name in &names {
            assert_eq!(fs::read(dest.join(name)).unwrap(), content)
        }
        fs::write(dest.join(&names[0]), "original").unwrap();
        let skip = download_into(&remote, dir, &items, &dest).await;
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
        let report = download_into(&remote, dir, &items, &dest).await;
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
        let skipped = download_into(&remote, dir, &items, &dest).await;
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
        assert_eq!(
            download_dir(
                &remote,
                &plan,
                &local,
                &mut Batch::new(false, std::iter::empty()),
                &mut Report::default()
            )
            .await
            .unwrap(),
            2
        );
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
        let r = download_into(&remote, &root, std::slice::from_ref(&folder), &dest).await;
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
    async fn folder_upload(view: Browser, dir: &str, remote: &Remote) {
        let name = Uuid::new_v4().to_string();
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let source = root.join(&name);
        let dest = root.join("bajada");
        fs::create_dir_all(source.join("sub con espacio/vacia")).unwrap();
        fs::create_dir_all(&dest).unwrap();
        let large = vec![67u8; 1024 * 1024 + 33];
        fs::write(source.join("sub con espacio/.oculto"), &large).unwrap();
        fs::write(source.join("cero"), []).unwrap();
        let single = root.join(format!("suelto-{name}.txt"));
        fs::write(&single, b"dos").unwrap();
        std::os::unix::fs::symlink(&root, source.join("ciclo")).unwrap();
        let plan = transfer::Plan::read(|| view.check(), dir, vec![source.clone(), single.clone()])
            .unwrap();
        assert_eq!(
            (plan.folders, plan.files, plan.bytes),
            (3, 3, large.len() as u64 + 3)
        );
        let result = plan.send(remote, None, &Default::default(), 42).await;
        assert_eq!(result.done, 6, "{result:?}");
        let p = remote.progress.current();
        assert_eq!(
            (p.bytes, p.total, p.completed, p.count),
            (plan.bytes, plan.bytes, 6, 6)
        );
        let items = [
            entry(remote, dir, &name).await,
            entry(remote, dir, single.file_name().unwrap().to_str().unwrap()).await,
        ];
        let result = download_into(remote, dir, &items, &dest).await;
        assert_eq!(result.done, 2, "{result:?}");
        let p = remote.progress.current();
        assert_eq!(
            (p.bytes, p.total, p.completed, p.count),
            (plan.bytes, plan.bytes, 6, 6)
        );
        let copy = dest.join(&name);
        assert!(copy.join("sub con espacio/vacia").is_dir());
        assert!(!copy.join("ciclo").exists());
        assert_eq!(
            fs::read(copy.join("sub con espacio/.oculto")).unwrap(),
            large
        );
        assert!(copy.join("cero").is_file());
        for f in items {
            delete_snapshot(remote, &snapshot(remote, dir, &f).await.unwrap())
                .await
                .unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn upload_download_with_progress() {
        let target = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&target).unwrap();
        let view = Browser::new("test".into(), "local-fixture".into());
        let remote = view.connect().await.unwrap();
        folder_upload(
            view,
            target.canonicalize().unwrap().to_str().unwrap(),
            &remote,
        )
        .await;
        fs::remove_dir(target).unwrap();
    }
    #[tokio::test]
    #[ignore = "Necesita el servidor temporal de tests/sftp_local.py"]
    async fn local_ssh_channel_upload_folder() {
        let view = Browser::new("test".into(), std::env::var("PUERTO_SFTP_FIXTURE").unwrap());
        let remote = view.connect().await.unwrap();
        let dir = remote.scan(".").await.unwrap().path;
        folder_upload(view.clone(), &dir, &remote).await;
        view.close();
        assert!(remote.scan(".").await.is_err());
    }

    #[tokio::test]
    async fn cancel_folder_batches_and_reuse_browser() {
        use tokio::time::{timeout, Duration};
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(tmp.join("source")).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let root = tmp.to_str().unwrap();
        let dir = tmp.join("dest");
        let source = tmp.join("source");
        fs::create_dir(&dir).unwrap();
        fs::write(source.join("child"), "content").unwrap();
        fs::write(tmp.join("later"), "later").unwrap();
        let view = Browser::new("test".into(), "local-fixture".into());
        for upload in [false, true] {
            let key = if upload { "up" } else { "down" };
            let ticket = view.transfers.start(key.into()).unwrap();
            let remote = view.connect().await.unwrap().controlled(&ticket);
            let transfers = view.transfers.clone();
            let signal = Arc::new(tokio::sync::Notify::new());
            let paused = signal.clone();
            let tx = Channel::new(move |v| {
                if let tauri::ipc::InvokeResponseBody::Json(json) = v {
                    let update: serde_json::Value = serde_json::from_str(&json).unwrap();
                    let name = update["name"].as_str().unwrap();
                    if name.ends_with(if upload { "/source" } else { "/child" }) {
                        transfers.action(key, "pause").unwrap();
                        signal.notify_one();
                    }
                }
                Ok(())
            });
            let batch = async {
                if upload {
                    let plan = transfer::Plan::read(
                        || view.check(),
                        dir.to_str().unwrap(),
                        vec![source.clone(), tmp.join("later")],
                    )
                    .unwrap();
                    plan.send(&remote, Some(tx), &Default::default(), 5).await
                } else {
                    let items = [
                        entry(&remote, root, "source").await,
                        entry(&remote, root, "later").await,
                    ];
                    download_batch(&remote, root, &items, &dir, Some(tx)).await
                }
            };
            tokio::pin!(batch);
            tokio::select! {
                _ = paused.notified() => {},
                r = &mut batch => panic!("No hubo pausa: {r:?}"),
                _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("Sin progreso"),
            }
            assert!(timeout(Duration::from_millis(35), &mut batch)
                .await
                .is_err());
            view.transfers.action(key, "cancel").unwrap();
            let report = timeout(Duration::from_secs(2), batch).await.unwrap();
            assert!(
                report.cancelled && report.errors.is_empty() && report.done == 0,
                "{report:?}"
            );
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        }
        let remote = view.connect().await.unwrap();
        let item = entry(&remote, root, "source").await;
        let result = download_into(&remote, root, &[item], &dir).await;
        assert_eq!(result.done, 1);
        assert_eq!(fs::read(dir.join("source/child")).unwrap(), b"content");
        fs::remove_dir_all(tmp).unwrap();
    }
    // Exercise actual SFTP I/O and the same channel/answer pair used by the webview.
    async fn conflict_roundtrip(socket: &str, upload: bool, choice: &'static str) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let view = Browser::new("conflicts".into(), socket.into());
        let ticket = view.transfers.start("batch".into()).unwrap();
        let remote = view.connect().await.unwrap().controlled(&ticket);
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&tmp).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let local = tmp.join("local");
        fs::create_dir_all(local.join("tree/sub")).unwrap();
        let dir = if socket == "local-fixture" {
            tmp.to_string_lossy().into_owned()
        } else {
            remote.scan(".").await.unwrap().path
        };
        let name = Uuid::new_v4().to_string();
        let server = join(&dir, &name).unwrap();
        remote.ensure_folder(&server).await.unwrap();
        remote
            .ensure_folder(&join(&server, "tree").unwrap())
            .await
            .unwrap();
        remote
            .ensure_folder(&format!("{server}/tree/sub"))
            .await
            .unwrap();
        let scratch = tmp.join("temp");
        let names = ["a.txt", "tree/sub/.config", "tree/sub/b.csv"];
        for path in names.iter().chain(["a (1).txt"].iter()) {
            fs::write(local.join(path), "mac").unwrap();
            fs::write(&scratch, "server").unwrap();
            remote
                .upload(&scratch, &format!("{server}/{path}"), None)
                .await
                .unwrap();
        }
        let seen = Arc::new(AtomicUsize::new(0));
        let check = seen.clone();
        let jobs = view.transfers.clone();
        let channel = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(json) = body {
                let data: serde_json::Value = serde_json::from_str(&json).unwrap();
                let q = &data["conflict"];
                if !q.is_null() {
                    let i = check.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(q["suggested"], "a (2).txt");
                    assert_eq!(q["incoming"], if upload { 3 } else { 6 });
                    assert_eq!(q["existing"], if upload { 6 } else { 3 });
                    assert_eq!(q["replaceable"], true);
                    if choice == "cancel" {
                        jobs.action("batch", "cancel").unwrap();
                    } else {
                        let mut reply =
                            serde_json::json!({"choice":choice,"all":true,"token":"stale"});
                        assert!(jobs
                            .answer("batch", serde_json::from_value(reply.clone()).unwrap())
                            .is_err());
                        reply["token"] = q["token"].clone();
                        if choice == "rename" {
                            // An invalid/occupied custom name must prompt again before remembering it.
                            if i > 0 {
                                assert!(q["error"].is_string());
                            }
                            reply["name"] = ["../bad", "a (1).txt", "personal.txt"][i].into();
                        }
                        jobs.answer("batch", serde_json::from_value(reply).unwrap())
                            .unwrap();
                    }
                }
            }
            Ok(())
        });
        let report = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            if upload {
                let plan = transfer::Plan::read(
                    || Ok(()),
                    &server,
                    vec![local.join("a.txt"), local.join("tree")],
                )
                .unwrap();
                plan.send(&remote, Some(channel), &Default::default(), 1)
                    .await
            } else {
                let items = [
                    entry(&remote, &server, "a.txt").await,
                    entry(&remote, &server, "tree").await,
                ];
                download_batch(&remote, &server, &items, &local, Some(channel)).await
            }
        })
        .await
        .unwrap();
        assert!(report.errors.is_empty(), "{report:?}");
        assert_eq!(report.cancelled, choice == "cancel");
        assert_eq!(
            seen.load(Ordering::SeqCst),
            if choice == "rename" { 3 } else { 1 }
        );
        assert_eq!(report.skipped, if choice == "skip" { 3 } else { 0 });
        let progress = remote.progress.current();
        if choice != "cancel" {
            assert_eq!(progress.completed, progress.count);
            assert_eq!(progress.total, progress.bytes);
            assert_eq!(
                progress.bytes,
                if choice == "skip" {
                    0
                } else if upload {
                    9
                } else {
                    18
                }
            );
        }
        let incoming = if upload { "mac" } else { "server" };
        let original = if upload { "server" } else { "mac" };
        let remote = view.connect().await.unwrap();
        let read = async |path: &'static str| {
            if upload {
                remote
                    .download(&format!("{server}/{path}"), &scratch, true)
                    .await
                    .unwrap();
                fs::read_to_string(&scratch).unwrap()
            } else {
                fs::read_to_string(local.join(path)).unwrap()
            }
        };
        for path in names {
            assert_eq!(
                read(path).await,
                if choice == "overwrite" {
                    incoming
                } else {
                    original
                }
            );
        }
        assert_eq!(read("a (1).txt").await, original);
        if choice == "rename" {
            for path in ["personal.txt", "tree/sub/.config (1)", "tree/sub/b (1).csv"] {
                assert_eq!(read(path).await, incoming);
            }
        }
        let folder = entry(&remote, &dir, &name).await;
        let clean = remote;
        delete_snapshot(&clean, &snapshot(&clean, &dir, &folder).await.unwrap())
            .await
            .unwrap();
        fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn file_conflicts_both_directions() {
        for upload in [true, false] {
            for choice in ["overwrite", "skip", "rename", "cancel"] {
                conflict_roundtrip("local-fixture", upload, choice).await;
            }
        }
    }

    #[tokio::test]
    #[ignore = "Usa el servidor SSH temporal"]
    async fn local_ssh_channel_conflicts() {
        let socket = std::env::var("PUERTO_SFTP_FIXTURE").unwrap();
        for upload in [true, false] {
            conflict_roundtrip(&socket, upload, "rename").await;
        }
    }
}
