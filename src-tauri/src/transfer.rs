use super::*;
use crate::conflict::{Batch, Resolution};
use crate::remote::{join, leaf, Remote};
use std::{
    collections::HashSet,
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
pub struct Control {
    mode: watch::Sender<Mode>,
    pending: Arc<conflict::Pending>,
}
impl Control {
    pub async fn decide(
        &self,
        progress: &Progress,
        question: conflict::Conflict,
    ) -> Res<conflict::Answer> {
        let mut mode = self.mode.subscribe();
        let answer = self.pending.ask(progress, question)?;
        let response = tokio::select! {
            _ = mode.wait_for(|m| *m == Mode::Cancelled) => Err("Transferencia cancelada.".into()),
            result = answer => result.map_err(err),
        };
        progress.question(None)?;
        self.checkpoint().await?;
        response
    }

    pub fn cancelled(&self) -> bool {
        *self.mode.borrow() == Mode::Cancelled
    }
    pub async fn checkpoint(&self) -> Res<()> {
        let mode = *self.mode.borrow();
        if mode == Mode::Running {
            return Ok(());
        }
        if mode == Mode::Paused {
            let mut rx = self.mode.subscribe();
            // Recheck the current value as well as future notifications.
            if *rx.wait_for(|m| *m != Mode::Paused).await.map_err(err)? == Mode::Running {
                return Ok(());
            }
        }
        Err("Transferencia cancelada.".into())
    }
    // Used only by the blocking Finder directory walk.
    pub fn scan_checkpoint(&self) -> Res<()> {
        if *self.mode.borrow() == Mode::Running {
            return Ok(());
        }
        tokio::runtime::Handle::current().block_on(self.checkpoint())
    }
}

// All jobs in one explorer share an SSH master, never an SFTP channel.
// Leave channels available for listing directories and syncing editor saves.
const PARALLEL: usize = 4;
#[derive(Clone)]
pub struct Transfers {
    jobs: Arc<Mutex<HashMap<String, Control>>>,
    slots: Arc<tokio::sync::Semaphore>,
    pub paths: Paths,
}
impl Default for Transfers {
    fn default() -> Self {
        Self {
            jobs: Default::default(),
            slots: Arc::new(tokio::sync::Semaphore::new(PARALLEL)),
            paths: Default::default(),
        }
    }
}

pub struct Ticket {
    owner: Transfers,
    key: String,
    pub control: Control,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.owner.jobs.lock().unwrap().remove(&self.key);
    }
}
impl Ticket {
    pub async fn acquire(
        &self,
        tx: &Channel<Update>,
        name: &str,
    ) -> Res<Option<tokio::sync::SemaphorePermit<'_>>> {
        let mut changes = self.control.mode.subscribe();
        let mut queued = false;
        loop {
            let mode = *changes.borrow_and_update();
            match mode {
                Mode::Cancelled => return Ok(None),
                Mode::Paused => {
                    changes.changed().await.map_err(err)?;
                    continue;
                }
                Mode::Running => {}
            }
            if let Ok(permit) = self.owner.slots.try_acquire() {
                return Ok(Some(permit));
            }
            if !queued {
                tx.send(Update {
                    name: name.into(),
                    queued: true,
                    ..Default::default()
                })
                .map_err(err)?;
                queued = true;
            }
            tokio::select! {
                biased;
                result = changes.changed() => result.map_err(err)?,
                permit = self.owner.slots.acquire() => return Ok(Some(permit.map_err(err)?)),
            }
        }
    }
}

impl Transfers {
    pub fn busy(&self) -> bool {
        !self.jobs.lock().unwrap().is_empty()
    }
    pub fn start(&self, key: String) -> Res<Ticket> {
        let mut jobs = self.jobs.lock().map_err(err)?;
        if jobs.contains_key(&key) {
            return Err("Identificador de transferencia repetido.".into());
        }
        let control = Control {
            mode: watch::channel(Mode::Running).0,
            pending: Default::default(),
        };
        jobs.insert(key.clone(), control.clone());
        Ok(Ticket {
            owner: self.clone(),
            key,
            control,
        })
    }
    pub fn answer(&self, key: &str, answer: conflict::Answer) -> Res<()> {
        let jobs = self.jobs.lock().map_err(err)?;
        let control = jobs.get(key).ok_or("La transferencia ya terminó.")?;
        control.pending.answer(answer)
    }
    pub fn action(&self, key: &str, action: &str) -> Res<()> {
        let jobs = self.jobs.lock().map_err(err)?;
        let control = jobs.get(key).ok_or("La transferencia ya terminó.")?;
        let mode = match action {
            "pause" => Mode::Paused,
            "resume" => Mode::Running,
            "cancel" => Mode::Cancelled,
            _ => return Err("Acción no válida.".into()),
        };
        if control.cancelled() {
            return Err("La transferencia se está cancelando.".into());
        }
        control.mode.send_replace(mode);
        Ok(())
    }
    pub fn cancel(&self) {
        for control in self.jobs.lock().unwrap().values() {
            control.mode.send_replace(Mode::Cancelled);
        }
    }
}

// Readers can share a source. Writers exclude the same path, its ancestors
// and its descendants. Never hold the registry mutex over an await.
#[derive(Default, Clone)]
pub struct Paths(Arc<Mutex<HashMap<Uuid, Claim>>>);
struct Claim {
    roots: Vec<PathBuf>,
    write: bool,
}
pub struct Reservation {
    owner: Paths,
    id: Uuid,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.owner.0.lock().unwrap().remove(&self.id);
    }
}
impl Paths {
    pub fn reserve(&self, roots: Vec<PathBuf>, write: bool) -> Res<Reservation> {
        let mut claims = self.0.lock().map_err(err)?;
        for root in &roots {
            if claims.values().any(|claim| {
                (write || claim.write)
                    && claim
                        .roots
                        .iter()
                        .any(|p| p.starts_with(root) || root.starts_with(p))
            }) {
                return Err(format!(
                    "«{}» está en uso por otra operación. Espera a que termine.",
                    root.display()
                ));
            }
        }
        let id = Uuid::new_v4();
        claims.insert(id, Claim { roots, write });
        Ok(Reservation {
            owner: self.clone(),
            id,
        })
    }
}

// The Mac's destination directory may be shared by several SSH tabs.
pub fn local_paths(paths: &[PathBuf], write: bool) -> Res<Reservation> {
    static LOCAL: std::sync::LazyLock<Paths> = std::sync::LazyLock::new(Paths::default);
    let roots = paths
        .iter()
        .map(|p| {
            let parent = p
                .parent()
                .ok_or("Ruta local no válida.")?
                .canonicalize()
                .map_err(err)?;
            let path = parent.join(p.file_name().ok_or("Nombre local no válido.")?);
            Ok(PathBuf::from(path.to_string_lossy().to_lowercase()))
        })
        .collect::<Res<_>>()?;
    LOCAL.reserve(roots, write)
}

#[derive(Clone, Default, Serialize, Debug)]
pub struct Update {
    pub conflict: Option<conflict::Conflict>,
    pub queued: bool,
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
    pub fn question(&self, conflict: Option<conflict::Conflict>) -> Res<()> {
        let (mut update, tx) = {
            let m = self.0.lock().map_err(err)?;
            (
                m.update.clone(),
                m.output
                    .clone()
                    .ok_or("No hay un canal para confirmar el reemplazo.")?,
            )
        };
        update.conflict = conflict;
        tx.send(update).map_err(err)
    }
    pub fn skip(&self, bytes: u64) {
        self.skip_many(bytes, 1)
    }
    pub fn skip_many(&self, bytes: u64, count: usize) {
        let mut m = self.0.lock().unwrap();
        m.update.total = m.update.total.saturating_sub(bytes);
        m.update.completed += count;
        m.publish(true);
    }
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
    #[cfg(all(test, unix))]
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
                if local::reparse(&meta) || (!directory && !meta.is_file()) {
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
        let mut text=format!("¿Subir a {dir}?\n\n{} archivos · {} carpetas · {} bytes\nLas carpetas se combinarán. Si un archivo ya existe, podrás elegir qué hacer. Se incluyen los ocultos.",self.files,self.folders,self.bytes);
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
        let mut batch = Batch::new(true, self.entries.iter().map(|n| PathBuf::from(&n.dest)));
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
            let res = node
                .send(
                    remote,
                    edits,
                    id,
                    &mut batch,
                    self.roots.contains(&node.dest),
                )
                .await;
            if matches!(res, Ok(false)) {
                result.skipped += 1;
                remote.progress.skip(node.meta.len());
                continue;
            }
            if res.is_ok() {
                remote.progress.finish();
            } else if node.dir {
                failed = Some(&node.dest);
            }
            if res.is_err() && remote.cancelled() {
                result.cancelled = true;
                break;
            }
            result.record(&node.dest, res.map(|_| ()));
        }
        result
    }
}
impl Local {
    async fn send(
        &self,
        remote: &Remote,
        edits: &editing::Edits,
        id: u32,
        batch: &mut Batch,
        root: bool,
    ) -> Res<bool> {
        remote.checkpoint().await?;
        let parent = self.dest.rsplit_once('/').ok_or("Ruta no válida.")?.0;
        remote
            .check_dir(if parent.is_empty() { "/" } else { parent })
            .await?;
        let m = fs::symlink_metadata(&self.path).map_err(err)?;
        if !local::same(&m, &self.meta)
            || m.file_type() != self.meta.file_type()
            || (!self.dir
                && (m.len() != self.meta.len() || m.modified().ok() != self.meta.modified().ok()))
        {
            return Err("El elemento local cambió desde la selección.".into());
        }
        if self.dir {
            remote.ensure_folder(&self.dest).await?;
            return Ok(true);
        }
        let mut old = remote.attrs(&self.dest).await?;
        let copy;
        let mut target = self.dest.as_str();
        if let Some(attrs) = &old {
            let existing = attrs.file_type().is_file().then(|| attrs.len());
            copy = batch
                .resolve(remote, Path::new(target), m.len(), existing, root)
                .await?;
            match &copy {
                Resolution::Skip => return Ok(false),
                Resolution::Overwrite => (),
                Resolution::Rename(path, _guard) => {
                    target = path.to_str().ok_or("Nombre no válido.")?;
                    old = None;
                    remote.progress.begin(target);
                }
            }
            remote
                .check_dir(if parent.is_empty() { "/" } else { parent })
                .await?;
        }
        if edits.active(id, target) {
            return Err("Archivo en edición.".into());
        }
        remote.upload_checked(&self.path, target, old, None).await?;
        Ok(true)
    }
}

#[cfg(all(test, unix))]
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
        assert!(remote.upload(&node.path, &node.dest, None).await.is_err());
        assert!(view.check().is_err());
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
                    .children(&dir)
                    .await
                    .unwrap()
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
        assert!(view.transfers.busy());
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

    #[test]
    fn reserve_paths_without_blocking_neighbours() {
        let paths = Paths::default();
        let reader = paths.reserve(vec!["/docs/a".into()], false).unwrap();
        let other = paths.reserve(vec!["/docs".into()], false).unwrap();
        assert!(paths.reserve(vec!["/docs/a".into()], true).is_err());
        drop(other);
        assert!(paths.reserve(vec!["/docs".into()], true).is_err());
        assert!(paths.reserve(vec!["/docs/ab".into()], true).is_ok());
        drop(reader);
        let writer = paths.reserve(vec!["/docs".into()], true).unwrap();
        assert!(paths.reserve(vec!["/docs/a".into()], false).is_err());
        drop(writer);
        assert!(paths.reserve(vec!["/docs/a".into()], true).is_ok());
    }

    #[tokio::test]
    async fn queue_is_cancellable_and_close_wakes_everyone() {
        use tokio::time::timeout;
        let jobs = Transfers::default();
        let tx = Channel::new(|_| Ok(()));
        let tickets: Vec<_> = (0..PARALLEL)
            .map(|i| jobs.start(i.to_string()).unwrap())
            .collect();
        let mut slots = vec![];
        for ticket in &tickets {
            slots.push(ticket.acquire(&tx, "file").await.unwrap().unwrap());
        }
        assert!(jobs.start("0".into()).is_err());
        let next = jobs.start("next".into()).unwrap();
        let last = jobs.start("last".into()).unwrap();
        let wait = next.acquire(&tx, "next");
        let cancelled = last.acquire(&tx, "last");
        tokio::pin!(wait, cancelled);
        let short = Duration::from_millis(25);
        assert!(timeout(short, &mut wait).await.is_err());
        assert!(timeout(short, &mut cancelled).await.is_err());
        jobs.action("last", "cancel").unwrap();
        assert!(timeout(short, cancelled).await.unwrap().unwrap().is_none());
        jobs.action("next", "pause").unwrap();
        slots.pop();
        assert!(timeout(short, &mut wait).await.is_err());
        jobs.action("next", "resume").unwrap();
        let _promoted = timeout(short, wait).await.unwrap().unwrap().unwrap();
        jobs.action("0", "pause").unwrap();
        jobs.cancel();
        for ticket in tickets.iter().chain([&next, &last]) {
            assert!(ticket.control.checkpoint().await.is_err());
        }
    }

    async fn parallel_transfers(socket: &str) {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&tmp).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let view = Browser::new("parallel".into(), socket.into());
        let setup = view.connect().await.unwrap();
        let root = if socket == "local-fixture" {
            tmp.to_str().unwrap().to_owned()
        } else {
            setup.scan(".").await.unwrap().path
        };
        let folder = Uuid::new_v4().to_string();
        setup.name_item(&root, None, &folder).await.unwrap();
        let dir = join(&root, &folder).unwrap();
        let source = tmp.join("source");
        let dest = tmp.join("download");
        let data = vec![176u8; 1_337_127];
        fs::write(&source, &data).unwrap();
        let origin = join(&dir, "original").unwrap();
        setup.upload(&source, &origin, None).await.unwrap();
        drop(setup);
        let first = view.transfers.start("cancel".into()).unwrap();
        let second = view.transfers.start("send".into()).unwrap();
        let third = view.transfers.start("receive".into()).unwrap();
        let a = view.connect().await.unwrap().controlled(&first);
        let b = view.connect().await.unwrap().controlled(&second);
        let c = view.connect().await.unwrap().controlled(&third);
        let target = join(&dir, "unfinished").unwrap();
        let complete = join(&dir, "complete").unwrap();
        let jobs = view.transfers.clone();
        let signal = Arc::new(tokio::sync::Notify::new());
        let ready = signal.clone();
        let tx = Channel::new(move |v| {
            if let tauri::ipc::InvokeResponseBody::Json(json) = v {
                let update: serde_json::Value = serde_json::from_str(&json).unwrap();
                if update["bytes"].as_u64().unwrap() > 0 {
                    jobs.action("cancel", "pause").unwrap();
                    ready.notify_one();
                }
            }
            Ok(())
        });
        a.progress.start(Some(tx), data.len() as u64, 1);
        a.progress.0.lock().unwrap().last = None;
        let run = async {
            let paused = a.upload(&source, &target, None);
            tokio::pin!(paused);
            tokio::select! {
                _ = signal.notified()=>{},
                result = &mut paused=>panic!("Subida sin pausa: {result:?}"),
            }
            let before = a.progress.current().bytes;
            assert!(before > 0 && before < data.len() as u64);
            let browse = async {
                let other = view.connect().await.unwrap();
                let list = other.scan(&dir).await.unwrap();
                assert!(list.entries.iter().any(|e| e.name == "original"));
                assert!(!list.entries.iter().any(|e| e.name.ends_with(".part")));
                other.scan(&root).await.unwrap();
            };
            let (up, down, ()) = tokio::join!(
                b.upload(&source, &complete, None),
                c.download(&origin, &dest, false),
                browse
            );
            assert_eq!(up.unwrap(), down.unwrap());
            assert_eq!(fs::read(&dest).unwrap(), data);
            assert_eq!(b.progress.current().bytes, data.len() as u64);
            assert_eq!(c.progress.current().bytes, data.len() as u64);
            assert_eq!(a.progress.current().bytes, before);
            view.transfers.action("cancel", "cancel").unwrap();
            assert!(paused.await.is_err());
            assert_eq!(b.children(&dir).await.unwrap().len(), 2);
        };
        tokio::time::timeout(Duration::from_secs(12), run)
            .await
            .unwrap();
        fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn browse_and_transfer_in_parallel() {
        parallel_transfers("local-fixture").await;
    }
    #[tokio::test]
    #[ignore = "Usa el servidor SSH de tests/sftp_local.py"]
    async fn local_ssh_channel_parallel() {
        parallel_transfers(&std::env::var("PUERTO_SFTP_FIXTURE").unwrap()).await;
    }
}
