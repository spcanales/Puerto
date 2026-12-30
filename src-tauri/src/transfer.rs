use super::*;
use crate::remote::{join, leaf, Remote};
use std::{
    collections::HashSet,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

use tokio::sync::watch;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Running,
    Paused,
    Cancelled,
}

#[derive(Clone)]
pub struct Control(watch::Sender<Mode>);
impl Control {
    pub fn cancelled(&self) -> bool {
        *self.0.borrow() == Mode::Cancelled
    }
    pub async fn checkpoint(&self) -> Res<()> {
        let mode = *self.0.borrow();
        if mode == Mode::Running {
            return Ok(());
        }
        if mode == Mode::Paused {
            let mut rx = self.0.subscribe();
            // Recheck the current value as well as future notifications.
            if *rx.wait_for(|m| *m != Mode::Paused).await.map_err(err)? == Mode::Running {
                return Ok(());
            }
        }
        Err("Transferencia cancelada.".into())
    }
    // Used only by the blocking Finder directory walk.
    pub fn scan_checkpoint(&self) -> Res<()> {
        if *self.0.borrow() == Mode::Running {
            return Ok(());
        }
        tokio::runtime::Handle::current().block_on(self.checkpoint())
    }
}

#[derive(Clone, Default)]
pub struct Transfers(Arc<Mutex<Option<(String, Control)>>>);

pub struct Ticket {
    owner: Transfers,
    pub control: Control,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.owner.0.lock().unwrap().take();
    }
}

impl Transfers {
    pub fn start(&self, key: String) -> Res<Ticket> {
        let mut slot = self.0.lock().map_err(err)?;
        if slot.is_some() {
            return Err("Ya hay una transferencia en curso.".into());
        }
        let control = Control(watch::channel(Mode::Running).0);
        *slot = Some((key, control.clone()));
        Ok(Ticket {
            owner: self.clone(),
            control,
        })
    }
    pub fn action(&self, key: &str, action: &str) -> Res<()> {
        let slot = self.0.lock().map_err(err)?;
        let (_, control) = slot
            .as_ref()
            .filter(|(k, _)| k == key)
            .ok_or("La transferencia ya terminó.")?;
        let mode = match action {
            "pause" => Mode::Paused,
            "resume" => Mode::Running,
            "cancel" => Mode::Cancelled,
            _ => return Err("Acción no válida.".into()),
        };
        if control.cancelled() {
            return Err("La transferencia se está cancelando.".into());
        }
        control.0.send_replace(mode);
        Ok(())
    }
    pub fn cancel(&self) {
        if let Some((_, control)) = self.0.lock().unwrap().as_ref() {
            control.0.send_replace(Mode::Cancelled);
        }
    }
}

#[derive(Clone, Default, Serialize, Debug)]
pub struct Update {
    pub name: String,
    pub bytes: u64,
    pub total: u64,
    pub completed: usize,
    pub count: usize,
}
#[derive(Default)]
struct Meter {
    update: Update,
    output: Option<Channel<Update>>,
    last: Option<Instant>,
}
impl Meter {
    fn publish(&mut self, force: bool) {
        if !force
            && self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_millis(85))
        {
            return;
        }
        if let Some(tx) = &self.output {
            let _ = tx.send(self.update.clone());
        }
        self.last = Some(Instant::now());
    }
}
#[derive(Default)]
pub struct Progress(Mutex<Meter>);
impl Progress {
    pub fn start(&self, tx: Option<Channel<Update>>, total: u64, count: usize) {
        let mut m = self.0.lock().unwrap();
        m.update = Update {
            total,
            count,
            ..Default::default()
        };
        m.output = tx;
        m.publish(true);
    }
    pub fn begin(&self, path: &str) {
        let mut m = self.0.lock().unwrap();
        m.update.name = path.into();
        let first = m.update.completed == 0;
        m.publish(first);
    }
    pub fn advance(&self, n: usize) {
        let mut m = self.0.lock().unwrap();
        m.update.bytes += n as u64;
        m.publish(false);
    }
    pub fn finish(&self) {
        let mut m = self.0.lock().unwrap();
        m.update.completed += 1;
        let last = m.update.completed == m.update.count;
        m.publish(last);
    }
    #[cfg(test)]
    pub fn current(&self) -> Update {
        self.0.lock().unwrap().update.clone()
    }
}

struct Local {
    path: PathBuf,
    dest: String,
    dir: bool,
    meta: fs::Metadata,
}
#[derive(Default)]
pub struct Plan {
    entries: Vec<Local>,
    skipped: usize,
    pub roots: Vec<String>,
    pub bytes: u64,
    pub files: usize,
    pub folders: usize,
}
fn base(path: &Path) -> Res<&str> {
    leaf(
        path.file_name()
            .and_then(|v| v.to_str())
            .ok_or("Nombre no válido.")?,
    )
}
impl Plan {
    pub fn read(check: impl Fn() -> Res<()>, dir: &str, paths: Vec<PathBuf>) -> Res<Self> {
        let mut plan = Self::default();
        let mut names = HashSet::new();
        for path in paths {
            if !path.is_absolute() {
                return Err("Selecciona una ruta absoluta.".into());
            }
            let name = base(&path)?;
            let dest = join(dir, name)?;
            if !names.insert(dest.clone()) {
                return Err(format!("Hay dos elementos llamados «{name}»."));
            }
            let mut stack = vec![(path, dest.clone())];
            let start = plan.entries.len();
            while let Some((path, remote)) = stack.pop() {
                check()?;
                let meta =
                    fs::symlink_metadata(&path).map_err(|e| format!("{} · {e}", path.display()))?;
                let directory = meta.is_dir();
                if !directory && !meta.is_file() {
                    plan.skipped += 1;
                    continue;
                }
                if directory {
                    plan.folders += 1;
                    for entry in
                        fs::read_dir(&path).map_err(|e| format!("{} · {e}", path.display()))?
                    {
                        check()?;
                        let child = entry.map_err(err)?.path();
                        let target = join(&remote, base(&child)?)?;
                        stack.push((child, target));
                    }
                } else {
                    plan.files += 1;
                    plan.bytes = plan
                        .bytes
                        .checked_add(meta.len())
                        .ok_or("La selección es demasiado grande.")?;
                }
                plan.entries.push(Local {
                    path,
                    dest: remote,
                    dir: directory,
                    meta,
                });
            }
            if plan.entries.len() > start {
                plan.roots.push(dest);
            }
        }
        if plan.entries.is_empty() {
            return Err("Selecciona archivos o carpetas normales. Se omiten los enlaces.".into());
        }
        Ok(plan)
    }
    pub fn message(&self, dir: &str) -> String {
        let mut text=format!("¿Subir a {dir}?\n\n{} archivos · {} carpetas · {} bytes\nLas carpetas se combinarán y los archivos con el mismo nombre se reemplazarán. Se incluyen los ocultos.",self.files,self.folders,self.bytes);
        if self.skipped > 0 {
            text.push_str(&format!(
                "\nSe omitirán {} enlaces o archivos especiales.",
                self.skipped
            ));
        }
        for root in self.roots.iter().take(8) {
            text.push_str(&format!("\n{root}"));
        }
        if self.roots.len() > 8 {
            text.push_str(&format!("\n… y {} más", self.roots.len() - 8));
        }
        text
    }
    pub async fn send(
        &self,
        remote: &Remote,
        tx: Option<Channel<Update>>,
        edits: &editing::Edits,
        id: u32,
    ) -> files::Report {
        let mut result = files::Report::default();
        remote.progress.start(tx, self.bytes, self.entries.len());
        let mut failed: Option<&str> = None;
        for node in &self.entries {
            if remote.checkpoint().await.is_err() {
                result.cancelled = true;
                break;
            }
            if failed.is_some_and(|p| {
                node.dest
                    .strip_prefix(p)
                    .is_some_and(|s| s.starts_with('/'))
            }) {
                continue;
            }
            failed = None;
            remote.progress.begin(&node.dest);
            let res = node.send(remote, edits, id).await;
            if res.is_ok() {
                remote.progress.finish();
            } else if node.dir {
                failed = Some(&node.dest);
            }
            if res.is_err() && remote.cancelled() {
                result.cancelled = true;
                break;
            }
            result.record(&node.dest, res);
        }
        result
    }
}
impl Local {
    async fn send(&self, remote: &Remote, edits: &editing::Edits, id: u32) -> Res<()> {
        remote.checkpoint().await?;
        let parent = self.dest.rsplit_once('/').ok_or("Ruta no válida.")?.0;
        remote
            .check_dir(if parent.is_empty() { "/" } else { parent })
            .await?;
        let m = fs::symlink_metadata(&self.path).map_err(err)?;
        if m.ino() != self.meta.ino()
            || m.dev() != self.meta.dev()
            || m.file_type() != self.meta.file_type()
            || (!self.dir
                && (m.len() != self.meta.len() || m.modified().ok() != self.meta.modified().ok()))
        {
            return Err("El elemento local cambió desde la selección.".into());
        }
        if self.dir {
            remote.ensure_folder(&self.dest).await
        } else {
            if edits.active(id, &self.dest) {
                return Err("Archivo en edición.".into());
            }
            remote
                .upload(&self.path, &self.dest, None)
                .await
                .map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::Browser;
    #[tokio::test]
    async fn cancellation_keeps_original_and_cleans_staging() {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(tmp.join("target")).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let src = tmp.join("big");
        let dir = tmp.join("target");
        let target = dir.join("big");
        fs::write(&src, vec![0u8; 2000000]).unwrap();
        fs::write(&target, "antes").unwrap();
        let view = Browser::new("test".into(), "local-fixture".into());
        let remote = view.connect().await.unwrap();
        let cancel = view.clone();
        let tx = Channel::new(move |v| {
            if let tauri::ipc::InvokeResponseBody::Json(json) = v {
                let data: serde_json::Value = serde_json::from_str(&json).unwrap();
                if data["bytes"].as_u64().unwrap() > 0 {
                    cancel.cancel();
                }
            }
            Ok(())
        });
        let plan = Plan::read(|| view.check(), dir.to_str().unwrap(), vec![src]).unwrap();
        remote.progress.start(Some(tx), plan.bytes, 1);
        remote.progress.0.lock().unwrap().last = None;
        let node = &plan.entries[0];
        assert!(node.send(&remote, &Default::default(), 1).await.is_err());
        assert_eq!(fs::read(target).unwrap(), b"antes");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        fs::remove_dir_all(tmp).unwrap();
    }

    async fn exercise_controls(socket: &str) {
        use tokio::time::timeout;
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&tmp).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let src = tmp.join("source");
        let dest = tmp.join("download");
        let data: Vec<_> = (0..1_400_007).map(|i| (i % 251) as u8).collect();
        fs::write(&src, &data).unwrap();
        let view = Browser::new("test".into(), socket.into());
        let dir = if socket == "local-fixture" {
            tmp.to_str().unwrap().to_string()
        } else {
            let remote = view.connect().await.unwrap();
            let root = remote.scan(".").await.unwrap().path;
            let folder = Uuid::new_v4().to_string();
            remote.name_item(&root, None, &folder).await.unwrap();
            join(&root, &folder).unwrap()
        };
        let name = Uuid::new_v4().to_string();
        let path = join(&dir, &name).unwrap();
        fs::write(&dest, b"antes").unwrap();
        view.connect()
            .await
            .unwrap()
            .upload(&dest, &path, None)
            .await
            .unwrap();
        for upload in [true, false] {
            for cancel in [true, false] {
                let key = Uuid::new_v4().to_string();
                let ticket = view.transfers.start(key.clone()).unwrap();
                assert!(view.transfers.action("stale", "cancel").is_err());
                let remote = view.connect().await.unwrap().controlled(&ticket);
                let transfers = view.transfers.clone();
                let pause_key = key.clone();
                let paused = Arc::new(tokio::sync::Notify::new());
                let signal = paused.clone();
                let triggered = std::sync::atomic::AtomicBool::new(false);
                let tx = Channel::new(move |v| {
                    if let tauri::ipc::InvokeResponseBody::Json(json) = v {
                        let event: serde_json::Value = serde_json::from_str(&json).unwrap();
                        if event["bytes"].as_u64().unwrap() > 0
                            && !triggered.swap(true, std::sync::atomic::Ordering::Relaxed)
                        {
                            transfers.action(&pause_key, "pause").unwrap();
                            signal.notify_one();
                        }
                    }
                    Ok(())
                });
                remote.progress.start(Some(tx), data.len() as u64, 1);
                remote.progress.0.lock().unwrap().last = None;
                let task = async {
                    if upload {
                        remote.upload(&src, &path, None).await
                    } else {
                        remote.download(&path, &dest, true).await
                    }
                };
                tokio::pin!(task);
                tokio::select! {
                    _ = paused.notified() => {},
                    r = &mut task => panic!("No se detuvo: {r:?}"),
                    _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("Sin progreso"),
                }
                let before = remote.progress.current().bytes;
                assert!(before > 0 && before < data.len() as u64);
                assert!(timeout(Duration::from_millis(100), &mut task)
                    .await
                    .is_err());
                assert_eq!(remote.progress.current().bytes, before);
                assert_eq!(fs::read(&dest).unwrap(), b"antes");
                // A second channel in the same browser is unaffected.
                let other = view.connect().await.unwrap();
                other.scan(&dir).await.unwrap();
                view.transfers
                    .action(&key, if cancel { "cancel" } else { "resume" })
                    .unwrap();
                let result = timeout(Duration::from_secs(8), task).await.unwrap();
                if cancel {
                    assert!(result.is_err());
                    assert!(view.transfers.action(&key, "resume").is_err());
                    assert_eq!(fs::read(&dest).unwrap(), b"antes");
                } else {
                    result.unwrap();
                    assert_eq!(remote.progress.current().bytes, data.len() as u64);
                }
                if upload {
                    let check = tmp.join("check");
                    other.download(&path, &check, true).await.unwrap();
                    assert_eq!(
                        fs::read(check).unwrap(),
                        if cancel {
                            b"antes".to_vec()
                        } else {
                            data.clone()
                        }
                    );
                }
                assert!(!fs::read_dir(&tmp).unwrap().any(|f| f
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".part")));
                assert!(!other
                    .scan(&dir)
                    .await
                    .unwrap()
                    .entries
                    .iter()
                    .any(|f| f.name.ends_with(".part")));
            }
        }
        assert_eq!(fs::read(&dest).unwrap(), data);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn controls_preserve_offsets_originals_and_browser() {
        exercise_controls("local-fixture").await
    }

    #[tokio::test]
    #[ignore = "Usa la sesión temporal creada por tests/sftp_local.py"]
    async fn local_ssh_channel_controls() {
        exercise_controls(&std::env::var("PUERTO_SFTP_FIXTURE").unwrap()).await
    }

    #[tokio::test]
    async fn closing_browser_wakes_paused_transfer() {
        let view = Browser::new("test".into(), "local-fixture".into());
        let ticket = view.transfers.start("one".into()).unwrap();
        view.transfers.action("one", "pause").unwrap();
        let wait = ticket.control.checkpoint();
        tokio::pin!(wait);
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut wait)
            .await
            .is_err());
        view.cancel();
        assert!(tokio::time::timeout(Duration::from_secs(1), wait)
            .await
            .unwrap()
            .is_err());
    }
}
