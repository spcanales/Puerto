// Decisions and reserved names belong to one transfer, never to a host.
use super::*;
use crate::{
    remote::{leaf, Remote},
    transfer::{Progress, Reservation},
};
use std::{collections::HashSet, path::Path};
use tokio::sync::oneshot;

#[derive(Clone, Debug, Serialize)]
pub struct Conflict {
    token: String,
    path: String,
    existing: Option<u64>,
    incoming: u64,
    replaceable: bool,
    folder: bool,
    suggested: String,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Overwrite,
    Skip,
    Rename,
}

#[derive(Deserialize)]
pub struct Answer {
    token: String,
    choice: Choice,
    all: bool,
    name: Option<String>,
}

#[derive(Default)]
pub struct Pending(Mutex<Option<(String, oneshot::Sender<Answer>)>>);
impl Pending {
    pub fn ask(&self, progress: &Progress, question: Conflict) -> Res<oneshot::Receiver<Answer>> {
        let (send, receive) = oneshot::channel();
        *self.0.lock().map_err(err)? = Some((question.token.clone(), send));
        progress.question(Some(question))?;
        Ok(receive)
    }
    pub fn answer(&self, answer: Answer) -> Res<()> {
        let mut pending = self.0.lock().map_err(err)?;
        let (_, sender) = pending
            .take_if(|(token, _)| *token == answer.token)
            .ok_or("Esta pregunta ya no está pendiente.")?;
        sender
            .send(answer)
            .map_err(|_| "La transferencia ya terminó.".into())
    }
}

#[tauri::command]
pub fn resolve_conflict(
    state: State<Sessions>,
    id: u32,
    view: String,
    transfer_id: String,
    answer: Answer,
) -> Res<()> {
    files::browser(&state, id, &view)?
        .transfers
        .answer(&transfer_id, answer)
}

pub enum Resolution {
    Overwrite,
    Skip,
    Rename(PathBuf, Option<Reservation>),
}

pub struct Batch {
    upload: bool,
    planned: HashSet<PathBuf>,
    policy: Option<Choice>,
    pub folder: bool,
}

fn key(upload: bool, path: &Path) -> PathBuf {
    if upload {
        path.to_owned()
    } else {
        path.to_string_lossy().to_lowercase().into()
    }
}

fn numbered(path: &Path, i: usize) -> Res<String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Nombre no válido.")?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    let suffix = format!(" ({i}){ext}");
    let end = stem.floor_char_boundary(255usize.saturating_sub(suffix.len()));
    Ok(if end == 0 {
        format!("Copia ({i})")
    } else {
        format!("{}{suffix}", &stem[..end])
    })
}

// Path::with_file_name inserts a backslash on Windows, even on SFTP paths.
fn replaced(path: &Path, name: &str, upload: bool) -> Res<PathBuf> {
    if upload {
        let (dir, _) = path
            .to_str()
            .and_then(|s| s.rsplit_once('/'))
            .ok_or("Ruta remota inválida.")?;
        Ok(PathBuf::from(format!("{dir}/{name}")))
    } else {
        local::valid_name(name)?;
        Ok(path.with_file_name(name))
    }
}
impl Batch {
    pub fn new(upload: bool, paths: impl Iterator<Item = PathBuf>) -> Self {
        Self {
            upload,
            planned: paths.map(|p| key(upload, &p)).collect(),
            policy: None,
            folder: false,
        }
    }

    async fn available(&self, remote: &Remote, path: &Path) -> Res<bool> {
        remote.checkpoint().await?;
        if self.planned.contains(&key(self.upload, path)) {
            return Ok(false);
        }
        if self.upload {
            Ok(remote
                .attrs(path.to_str().ok_or("Ruta no válida.")?)
                .await?
                .is_none())
        } else {
            Ok(local_info(path)?.is_none())
        }
    }

    async fn suggest(&self, remote: &Remote, path: &Path) -> Res<String> {
        for i in 1.. {
            let name = numbered(path, i)?;
            if self
                .available(remote, &replaced(path, &name, self.upload)?)
                .await?
            {
                return Ok(name);
            }
        }
        unreachable!()
    }

    // A parent directory already held for writing also protects renamed children.
    pub async fn resolve(
        &mut self,
        remote: &Remote,
        path: &Path,
        incoming: u64,
        existing: Option<u64>,
        root: bool,
    ) -> Res<Resolution> {
        let replaceable =
            !self.folder && existing.is_some() && (!self.upload || remote.can_replace());
        let mut error = None;
        loop {
            remote.checkpoint().await?;
            let policy = self
                .policy
                .filter(|p| *p != Choice::Overwrite || replaceable);
            let (choice, name, all) = if let Some(choice) = policy {
                (choice, None, false)
            } else {
                let suggested = self.suggest(remote, path).await?;
                let question = Conflict {
                    token: Uuid::new_v4().to_string(),
                    path: path.to_string_lossy().into_owned(),
                    existing,
                    incoming,
                    replaceable,
                    folder: self.folder,
                    suggested: suggested.clone(),
                    error: error.take(),
                };
                let control = remote
                    .control
                    .as_ref()
                    .ok_or("El destino existe. Falta la confirmación.")?;
                let answer = control.decide(&remote.progress, question).await?;
                (answer.choice, answer.name.or(Some(suggested)), answer.all)
            };
            let resolution = match choice {
                Choice::Skip => Resolution::Skip,
                Choice::Overwrite if replaceable => Resolution::Overwrite,
                Choice::Overwrite => return Err("No se puede reemplazar este destino.".into()),
                Choice::Rename => {
                    let name = match name {
                        Some(name) => name,
                        None => self.suggest(remote, path).await?,
                    };
                    if name.trim().is_empty() || leaf(&name).is_err() || name.len() > 255 {
                        error = Some("Escribe un nombre válido sin barras.".into());
                        continue;
                    }
                    let dest = match replaced(path, &name, self.upload) {
                        Ok(path) => path,
                        Err(e) => {
                            error = Some(e);
                            continue;
                        }
                    };
                    if !self.available(remote, &dest).await? {
                        error = Some(format!(
                            "«{name}» ya existe o pertenece al lote. Elige otro nombre."
                        ));
                        continue;
                    }
                    let guard = if !root {
                        None
                    } else if self.upload {
                        Some(remote.reserve_copy(&dest)?)
                    } else {
                        Some(transfer::local_paths(std::slice::from_ref(&dest), true)?)
                    };
                    self.planned.insert(key(self.upload, &dest));
                    Resolution::Rename(dest, guard)
                }
            };
            if all {
                self.policy = Some(choice);
            }
            return Ok(resolution);
        }
    }
}

// Permission failures must never be interpreted as a free name.
pub fn local_info(path: &Path) -> Res<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(info) => Ok(Some(info)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}
