use super::*;
use crate::remote::{join, leaf, Browser, Remote};
use std::{
    collections::HashSet,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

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
    pub fn read(view: &Browser, dir: &str, paths: Vec<PathBuf>) -> Res<Self> {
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
                view.check()?;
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
                        view.check()?;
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
            result.record(&node.dest, res);
            if remote.check().is_err() {
                break;
            }
        }
        result
    }
}
impl Local {
    async fn send(&self, remote: &Remote, edits: &editing::Edits, id: u32) -> Res<()> {
        remote.check()?;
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
        let plan = Plan::read(&view, dir.to_str().unwrap(), vec![src]).unwrap();
        remote.progress.start(Some(tx), plan.bytes, 1);
        remote.progress.0.lock().unwrap().last = None;
        let node = &plan.entries[0];
        assert!(node.send(&remote, &Default::default(), 1).await.is_err());
        assert_eq!(fs::read(target).unwrap(), b"antes");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        fs::remove_dir_all(tmp).unwrap();
    }
}
