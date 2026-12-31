// Exact SFTP v3 paths over the ControlMaster of the selected terminal.
// This mode never falls back to a second SSH login.
use super::*;
use futures_util::{future::try_join_all, stream, StreamExt};
use russh_sftp::{
    client::{error::Error, RawSftpSession},
    protocol::{FileAttributes as Attr, OpenFlags, Packet, StatusCode},
};
use sha2::{Digest, Sha256};
use std::path::Path;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(unix)]
use tokio::process::{ChildStdin, ChildStdout};
const BLOCK: usize = 32768;
pub type Hash = [u8; 32];
pub const CONFLICT: &str =
    "El original cambió en el servidor. Se conservó tu copia local sin sobrescribirlo.";
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub bytes: u64,
    pub modified: Option<u32>,
}
#[derive(Serialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
}
pub fn leaf(name: &str) -> Res<&str> {
    if cfg!(windows) && name.contains('\\') {
        return Err("Nombre incompatible con Windows.".into());
    }
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name.chars().any(char::is_control)
    {
        return Err(
            "Nombre no válido. Usa un solo nombre sin barras ni caracteres de control.".into(),
        );
    }
    Ok(name)
}
pub fn join(dir: &str, name: &str) -> Res<String> {
    if !dir.starts_with('/')
        || dir.chars().any(char::is_control)
        || dir.split('/').any(|s| matches!(s, "." | ".."))
    {
        return Err("Ruta SFTP no válida.".into());
    }
    Ok(format!("{}/{}", dir.trim_end_matches('/'), leaf(name)?))
}
fn explain(e: Error) -> String {
    match e {
        Error::Status(s) if s.status_code == StatusCode::PermissionDenied => {
            "Permiso denegado en el servidor.".into()
        }
        Error::Status(s) if s.status_code == StatusCode::NoSuchFile => {
            "El archivo o la carpeta ya no existe.".into()
        }
        Error::Timeout => "El servidor SFTP tardó demasiado en responder.".into(),
        other => other.to_string(),
    }
}
#[cfg(unix)]
type Socket = String;
#[cfg(windows)]
use lifecycle::Socket;
#[derive(Clone)]
pub struct Browser {
    pub token: String,
    pub transfers: transfer::Transfers,
    socket: Socket,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(unix)]
    children: Arc<Mutex<HashMap<u32, Child>>>,
    #[cfg(windows)]
    closed: tokio::sync::watch::Sender<bool>,
    staging_prefix: String,
}
impl Browser {
    pub fn new(token: String, socket: Socket) -> Self {
        Self {
            token,
            socket,
            transfers: Default::default(),
            cancelled: Default::default(),
            #[cfg(unix)]
            children: Default::default(),
            #[cfg(windows)]
            closed: tokio::sync::watch::channel(false).0,
            staging_prefix: format!(".puerto-{}-", Uuid::new_v4()),
        }
    }
    pub fn check(&self) -> Res<()> {
        if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            Err("Se cerró el explorador SFTP.".into())
        } else {
            Ok(())
        }
    }
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        self.transfers.cancel();
    }
    #[cfg(windows)]
    pub fn close(&self) {
        self.cancel();
        self.closed.send_replace(true);
    }
    #[cfg(unix)]
    pub fn close(&self) {
        self.cancel();
        // Allow an interrupted transfer to unlink its staging file first.
        for _ in 0..25 {
            if self.children.lock().unwrap().is_empty() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        for (_, child) in self.children.lock().unwrap().drain() {
            reap(child);
        }
    }
    #[cfg(windows)]
    pub async fn connect(&self) -> Res<Remote> {
        self.check()?;
        let mut closed = self.closed.subscribe();
        let channel = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            self.socket.channel_open_session(),
        )
        .await
        .map_err(|_| "Tiempo de espera SFTP agotado.")?
        .map_err(err)?;
        self.check()?;
        channel.request_subsystem(true, "sftp").await.map_err(err)?;
        let mut stream = channel.into_stream();
        let (io, mut bridge) = tokio::io::duplex(256 * 1024);
        tokio::spawn(async move {
            tokio::select! {
                _ = closed.changed()=>{},
                _ = tokio::io::copy_bidirectional(&mut bridge,&mut stream)=>{}
            }
        });
        Remote::from_io(io, Process { view: self.clone() }).await
    }
    #[cfg(unix)]
    pub async fn connect(&self) -> Res<Remote> {
        self.check()?;
        #[cfg(all(test, unix))]
        if self.socket == "local-fixture" {
            let server = if cfg!(target_os = "linux") {
                "/usr/lib/openssh/sftp-server"
            } else {
                "/usr/libexec/sftp-server"
            };
            return Remote::start(Command::new(server), self.clone()).await;
        }
        let socket = &self.socket;
        if !Path::new(socket).exists() {
            return Err("Termina de iniciar sesión SSH y pulsa Actualizar.".into());
        }
        let mut cmd = Command::new("/usr/bin/ssh");
        cmd.args([
            "-T",
            "-F",
            "/dev/null",
            "-S",
            socket,
            "-o",
            "ProxyCommand=/usr/bin/false",
            "-o",
            "BatchMode=yes",
            "-s",
            "localhost",
            "sftp",
        ]);
        Remote::start(cmd, self.clone()).await
    }
}
#[cfg(unix)]
fn reap(mut child: Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    // Keep ownership until wait has consumed the exit status, even if the
    // Tokio runtime or the webview is already shutting down.
    let _ = child.kill();
    while let Err(e) = child.wait() {
        if e.kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
}
struct Process {
    view: Browser,
    #[cfg(unix)]
    pid: u32,
}
#[cfg(unix)]
impl Drop for Process {
    fn drop(&mut self) {
        let mut children = self.view.children.lock().unwrap();
        if let Some(child) = children.remove(&self.pid) {
            reap(child);
        }
    }
}
pub struct Remote {
    client: RawSftpSession,
    atomic: bool,
    copy_data: bool,
    process: Process,
    pub progress: transfer::Progress,
    pub control: Option<transfer::Control>,
}
impl Remote {
    pub fn can_replace(&self) -> bool {
        self.atomic
    }
    pub fn controlled(mut self, ticket: &transfer::Ticket) -> Self {
        self.control = Some(ticket.control.clone());
        self
    }
    pub fn cancelled(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(transfer::Control::cancelled)
    }
    pub async fn checkpoint(&self) -> Res<()> {
        self.process.view.check()?;
        if let Some(control) = &self.control {
            control.checkpoint().await?;
        }
        Ok(())
    }
    #[cfg(all(test, unix))]
    pub async fn connect(socket: &str) -> Res<Self> {
        Browser::new("test".into(), socket.into()).connect().await
    }
    #[cfg(all(test, unix))]
    pub async fn local() -> Self {
        Self::connect("local-fixture").await.unwrap()
    }
    #[cfg(unix)]
    async fn start(mut cmd: Command, view: Browser) -> Res<Self> {
        let (process, stdout, stdin) = {
            let mut children = view.children.lock().unwrap();
            view.check()?;
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(err)?;
            let pid = child.id();
            let stdout = child.stdout.take().unwrap();
            let stdin = child.stdin.take().unwrap();
            children.insert(pid, child);
            (
                Process {
                    view: view.clone(),
                    pid,
                },
                stdout,
                stdin,
            )
        };
        let io = tokio::io::join(
            ChildStdout::from_std(stdout).map_err(err)?,
            ChildStdin::from_std(stdin).map_err(err)?,
        );
        Self::from_io(io, process).await
    }
    async fn from_io(
        io: impl tokio::io::AsyncRead + AsyncWrite + Send + Unpin + 'static,
        process: Process,
    ) -> Res<Self> {
        let view = &process.view;
        let client = RawSftpSession::new(io);
        client.set_timeout(30);
        let info = client
            .init()
            .await
            .map_err(|e| format!("No se pudo iniciar SFTP. {e}"))?;
        view.check()?;
        Ok(Self {
            client,
            copy_data: info.extensions.get("copy-data").is_some_and(|v| v == "1"),
            atomic: info.extensions.contains_key("posix-rename@openssh.com"),
            process,
            control: None,
            progress: Default::default(),
        })
    }
    pub async fn ensure_folder(&self, path: &str) -> Res<()> {
        self.checkpoint().await?;
        if let Some(attrs) = self.attrs(path).await? {
            if !attrs.file_type().is_dir() {
                return Err(format!("El destino {path} no es una carpeta normal."));
            }
        } else {
            self.checkpoint().await?;
            self.client
                .mkdir(path, Attr::empty())
                .await
                .map_err(explain)?;
        }
        self.check_dir(path).await
    }
    async fn canonical(&self, path: &str) -> Res<String> {
        self.checkpoint().await?;
        Ok(self
            .client
            .realpath(path)
            .await
            .map_err(explain)?
            .files
            .into_iter()
            .next()
            .ok_or("Ruta desconocida.")?
            .filename)
    }
    // Recursive operations must stay under the canonical path shown in the panel.
    pub async fn check_dir(&self, path: &str) -> Res<()> {
        if self.canonical(path).await? != path
            || !self
                .attrs(path)
                .await?
                .is_some_and(|a| a.file_type().is_dir())
        {
            return Err(format!(
                "La ruta {path} cambió o contiene un enlace. Actualiza la lista."
            ));
        }
        Ok(())
    }
    pub async fn scan(&self, path: &str) -> Res<Listing> {
        let root = self.canonical(path).await?;
        let mut listing = self.list_dir(root, false).await?;
        // An upload can finish between READDIR and rendering the listing.
        // Only hide staging files belonging to this particular explorer.
        let prefix = &self.process.view.staging_prefix;
        listing
            .entries
            .retain(|entry| !(entry.name.starts_with(prefix) && entry.name.ends_with(".part")));
        Ok(listing)
    }
    pub async fn children(&self, path: &str) -> Res<Vec<Entry>> {
        self.check_dir(path).await?;
        Ok(self.list_dir(path.to_owned(), true).await?.entries)
    }
    async fn list_dir(&self, root: String, strict: bool) -> Res<Listing> {
        let handle = self.client.opendir(&root).await.map_err(explain)?.handle;
        let mut entries = vec![];
        let mut invalid = false;
        loop {
            self.checkpoint().await?;
            match self.client.readdir(&handle).await {
                Ok(names) => {
                    if names.files.is_empty() {
                        break;
                    }
                    for file in names.files {
                        if matches!(file.filename.as_str(), "." | "..") {
                            continue;
                        }
                        let t = file.attrs.file_type();
                        if leaf(&file.filename).is_err() || t.is_other() {
                            invalid = true;
                            continue;
                        }
                        entries.push(Entry {
                            name: file.filename,
                            dir: t.is_dir(),
                            link: t.is_symlink(),
                            bytes: file.attrs.len(),
                            modified: file.attrs.mtime,
                        });
                    }
                }
                Err(Error::Status(s)) if s.status_code == StatusCode::Eof => break,
                Err(e) => return Err(explain(e)),
            }
        }
        self.client.close(handle).await.map_err(explain)?;
        if strict && invalid {
            return Err(format!(
                "Hay nombres o tipos de archivo no admitidos en {root}."
            ));
        }
        entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase(), e.name.clone()));
        Ok(Listing {
            path: root,
            entries,
        })
    }
    pub fn reserve_copy(&self, path: &Path) -> Res<transfer::Reservation> {
        self.process
            .view
            .transfers
            .paths
            .reserve(vec![path.to_owned()], true)
    }
    pub async fn attrs(&self, path: &str) -> Res<Option<Attr>> {
        self.checkpoint().await?;
        match self.client.lstat(path).await {
            Ok(a) => Ok(Some(a.attrs)),
            Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
            Err(e) => Err(explain(e)),
        }
    }
    async fn regular(&self, path: &str) -> Res<Attr> {
        self.attrs(path)
            .await?
            .filter(|a| a.file_type().is_file())
            .ok_or_else(|| "El archivo no existe, es un enlace o no es un archivo normal.".into())
    }
    pub async fn check_entry(&self, path: &str, entry: &Entry) -> Res<()> {
        let attrs = self
            .attrs(path)
            .await?
            .ok_or_else(|| format!("{path} ya no existe."))?;
        let kind = attrs.file_type();
        if kind.is_other()
            || kind.is_dir() != entry.dir
            || kind.is_symlink() != entry.link
            || (!entry.dir && attrs.len() != entry.bytes)
            || attrs.mtime != entry.modified
        {
            return Err(format!(
                "{path} cambió desde la selección. Actualiza la lista."
            ));
        }
        Ok(())
    }
    pub async fn name_item(&self, dir: &str, item: Option<&Entry>, name: &str) -> Res<()> {
        if name.trim().is_empty() {
            return Err("Escribe un nombre.".into());
        }
        let dest = join(dir, name)?;
        self.check_dir(dir).await?;
        if self.attrs(&dest).await?.is_some() {
            return Err("Ya existe un elemento con ese nombre.".into());
        }
        if let Some(source) = item {
            if source.link {
                return Err("No se pueden renombrar enlaces.".into());
            }
            let from = join(dir, &source.name)?;
            self.check_entry(&from, source).await?;
            // Standard SFTP v3 rename refuses existing destinations.
            self.client.rename(from, dest).await.map_err(explain)?;
        } else {
            self.checkpoint().await?;
            self.client
                .mkdir(dest, Attr::empty())
                .await
                .map_err(explain)?;
        }
        Ok(())
    }
    pub async fn remove(&self, dir: &str, entry: &Entry) -> Res<()> {
        let path = join(dir, &entry.name)?;
        self.check_dir(dir).await?;
        if entry.dir {
            // Removing the children changes the directory timestamp.
            self.check_dir(&path).await?;
            self.client
                .rmdir(&path)
                .await
                .map_err(|e| format!("{path} · {}", explain(e)))?;
        } else {
            self.check_entry(&path, entry).await?;
            // SFTP REMOVE unlinks a symlink itself, never its target.
            self.client
                .remove(&path)
                .await
                .map_err(|e| format!("{path} · {}", explain(e)))?;
        }
        Ok(())
    }
    // Pipeline reads while preserving order, even for servers returning short packets.
    async fn read_block(&self, h: &str, start: u64, total: u64) -> Res<Vec<u8>> {
        self.checkpoint().await?;
        let count = (total - start).min(BLOCK as u64) as usize;
        let mut block = Vec::with_capacity(count);
        while block.len() < count {
            let data = self
                .client
                .read(h, start + block.len() as u64, (count - block.len()) as u32)
                .await
                .map_err(explain)?
                .data;
            if data.is_empty() || data.len() > count - block.len() {
                return Err("Respuesta SFTP incompleta.".into());
            }
            block.extend_from_slice(&data);
        }
        Ok(block)
    }
    async fn copy_to(&self, remote: &str, mut out: impl AsyncWrite + Unpin) -> Res<Hash> {
        let attrs = self.regular(remote).await?;
        let size = attrs.size.ok_or("El servidor no indicó el tamaño.")?;
        let h = self
            .client
            .open(remote, OpenFlags::READ, Attr::empty())
            .await
            .map_err(explain)?
            .handle;
        let result = async {
            let mut hash = Sha256::new();
            let mut blocks = stream::iter((0..size).step_by(BLOCK))
                .map(|offset| self.read_block(&h, offset, size))
                .buffered(12);
            loop {
                self.checkpoint().await?;
                let Some(data) = blocks.next().await else {
                    break;
                };
                let data = data?;
                hash.update(&data);
                self.checkpoint().await?;
                out.write_all(&data).await.map_err(err)?;
                self.progress.advance(data.len());
            }
            out.flush().await.map_err(err)?;
            let after = self.regular(remote).await?;
            if attrs.size != after.size || attrs.mtime != after.mtime {
                return Err(CONFLICT.into());
            }
            Ok(hash.finalize().into())
        }
        .await;
        self.client.close(&h).await.map_err(explain)?;
        result
    }
    pub async fn download(&self, remote: &str, dest: &Path, overwrite: bool) -> Res<Hash> {
        let existing = if overwrite {
            conflict::local_info(dest)?
        } else {
            None
        };
        self.download_checked(remote, dest, existing.as_ref()).await
    }
    pub async fn download_checked(
        &self,
        remote: &str,
        dest: &Path,
        existing: Option<&fs::Metadata>,
    ) -> Res<Hash> {
        self.checkpoint().await?;
        let parent = dest.parent().ok_or("Falta la carpeta de destino.")?;
        let directory = parent.canonicalize().map_err(err)?;
        let tmp = directory.join(format!(".puerto-{}.part", Uuid::new_v4()));
        let mut file = local::create_options().open(&tmp).await.map_err(err)?;
        let result = async {
            let hash = self.copy_to(remote, &mut file).await?;
            file.sync_all().await.map_err(err)?;
            drop(file);
            self.checkpoint().await?;
            if parent.canonicalize().map_err(err)? != directory {
                return Err("La carpeta de descarga cambió.".into());
            }
            let target = directory.join(dest.file_name().ok_or("Nombre no válido.")?);
            if let Some(before) = existing {
                let now = target.symlink_metadata().map_err(err)?;
                if !now.is_file()
                    || !local::same(before, &now)
                    || before.len() != now.len()
                    || before.modified().ok() != now.modified().ok()
                {
                    return Err("El archivo local cambió. Se conservó la versión actual.".into());
                }
                tokio::fs::rename(&tmp, &target).await.map_err(err)?
            } else {
                #[cfg(windows)]
                local::move_new(&tmp, &target)?;
                #[cfg(unix)]
                tokio::fs::hard_link(&tmp, &target).await.map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        "Ya existe en la carpeta de descarga.".to_string()
                    } else {
                        err(e)
                    }
                })?
            }
            Ok(hash)
        }
        .await;
        let _ = tokio::fs::remove_file(tmp).await;
        result
    }
    async fn upload_blocks(&self, h: &str, local: &Path) -> Res<Hash> {
        let mut input = local::read_options().open(local).await.map_err(err)?;
        let meta = input.metadata().await.map_err(err)?;
        if !meta.is_file() || local::reparse(&meta) {
            return Err("Selecciona un archivo normal.".into());
        }
        let mut offset = 0u64;
        let mut buf = vec![0; BLOCK * 12];
        let mut hash = Sha256::new();
        loop {
            self.checkpoint().await?;
            let n = input.read(&mut buf).await.map_err(err)?;
            if n == 0 {
                break;
            }
            self.checkpoint().await?;
            hash.update(&buf[..n]);
            try_join_all(buf[..n].chunks(BLOCK).enumerate().map(|(i, part)| {
                self.client
                    .write(h, offset + (i * BLOCK) as u64, part.to_vec())
            }))
            .await
            .map_err(explain)?;
            offset += n as u64;
            self.progress.advance(n);
        }
        let after = tokio::fs::symlink_metadata(local).await.map_err(err)?;
        if offset != meta.len()
            || !local::same(&meta, &after)
            || meta.len() != after.len()
            || meta.modified().ok() != after.modified().ok()
        {
            return Err("El archivo local cambió durante la subida.".into());
        }
        Ok(hash.finalize().into())
    }
    // Standard SFTP rename is create-only. Only explicitly approved file
    // replacements use the server's atomic POSIX rename extension.
    pub async fn publish_remote(&self, from: &str, to: &str, old: Option<Attr>) -> Res<()> {
        self.checkpoint().await?;
        let Some(before) = old else {
            return self
                .client
                .rename(from, to)
                .await
                .map(|_| ())
                .map_err(explain);
        };
        if !self.atomic || !before.file_type().is_file() {
            return Err("Este destino no permite un reemplazo seguro.".into());
        }
        let now = self.regular(to).await?;
        if now.mtime != before.mtime || now.size != before.size {
            return Err("El destino cambió. Se conservó la versión actual.".into());
        }
        let mut payload = Vec::new();
        for s in [from, to] {
            payload.extend_from_slice(&(s.len() as u32).to_be_bytes());
            payload.extend_from_slice(s.as_bytes());
        }
        self.checkpoint().await?;
        match self
            .client
            .extended("posix-rename@openssh.com", payload)
            .await
            .map_err(explain)?
        {
            Packet::Status(s) if s.status_code == StatusCode::Ok => Ok(()),
            Packet::Status(s) => Err(explain(Error::Status(s))),
            _ => Err("No se confirmó el reemplazo remoto.".into()),
        }
    }

    async fn stage(&self, dest: &str) -> Res<(String, String)> {
        self.checkpoint().await?;
        let (folder, _) = dest.rsplit_once('/').ok_or("Ruta inválida.")?;
        let tmp = format!(
            "{folder}/{}{}.part",
            self.process.view.staging_prefix,
            Uuid::new_v4()
        );
        let mut attrs = Attr::empty();
        attrs.permissions = Some(0o600);
        let h = self
            .client
            .open(
                &tmp,
                OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                attrs,
            )
            .await
            .map_err(explain)?
            .handle;
        Ok((tmp, h))
    }

    async fn copy_blocks(&self, input: &str, output: &str, size: u64) -> Res<()> {
        let mut offset = 0;
        let mut direct = self.copy_data;
        while offset < size {
            self.checkpoint().await?;
            let n = if direct {
                let n = (size - offset).min(1024 * 1024);
                let mut payload = Vec::new();
                for (index, handle) in [input, output].into_iter().enumerate() {
                    payload.extend_from_slice(&(handle.len() as u32).to_be_bytes());
                    payload.extend_from_slice(handle.as_bytes());
                    payload.extend_from_slice(&offset.to_be_bytes());
                    if index == 0 {
                        payload.extend_from_slice(&n.to_be_bytes());
                    }
                }
                match self.client.extended("copy-data", payload).await {
                    Ok(Packet::Status(s)) if s.status_code == StatusCode::Ok => n,
                    Ok(Packet::Status(s)) | Err(Error::Status(s))
                        if s.status_code == StatusCode::OpUnsupported =>
                    {
                        direct = false;
                        continue;
                    }
                    Ok(Packet::Status(s)) => return Err(explain(Error::Status(s))),
                    Err(e) => return Err(explain(e)),
                    _ => return Err("El servidor no confirmó la copia.".into()),
                }
            } else {
                // Bound memory and keep SSH responsive even on servers lacking copy-data.
                let end = (size - offset).min((BLOCK * 12) as u64) + offset;
                try_join_all((offset..end).step_by(BLOCK).map(|pos| async move {
                    let data = self.read_block(input, pos, size).await?;
                    self.checkpoint().await?;
                    self.client.write(output, pos, data).await.map_err(explain)
                }))
                .await?;
                end - offset
            };
            self.progress.advance(n as usize);
            offset += n;
        }
        Ok(())
    }

    pub async fn copy_remote(
        &self,
        source: &str,
        item: &Entry,
        dest: &str,
        old: Option<Attr>,
    ) -> Res<()> {
        let attrs = self.regular(source).await?;
        let (tmp, output) = self.stage(dest).await?;
        let result = async {
            let copy = async {
                let input = self
                    .client
                    .open(source, OpenFlags::READ, Attr::empty())
                    .await
                    .map_err(explain)?
                    .handle;
                let result = self.copy_blocks(&input, &output, item.bytes).await;
                self.client.close(input).await.map_err(explain)?;
                result
            }
            .await;
            self.client.close(output).await.map_err(explain)?;
            copy?;
            self.check_entry(source, item).await?;
            let (parent, _) = dest.rsplit_once('/').ok_or("Ruta inválida.")?;
            self.check_dir(if parent.is_empty() { "/" } else { parent })
                .await?;
            if self.regular(&tmp).await?.size != Some(item.bytes) {
                return Err("La copia remota quedó incompleta.".into());
            }
            if let Some(mode) = old.as_ref().unwrap_or(&attrs).permissions {
                let mut permissions = Attr::empty();
                permissions.permissions = Some(mode & 0o777);
                self.client
                    .setstat(&tmp, permissions)
                    .await
                    .map_err(explain)?;
            }
            self.publish_remote(&tmp, dest, old).await
        }
        .await;
        if result.is_err() {
            let _ = self.client.remove(&tmp).await;
        }
        result
    }

    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        expected: Option<(Hash, Hash)>,
    ) -> Res<Hash> {
        self.checkpoint().await?;
        let old = self.attrs(remote).await?;
        self.upload_checked(local, remote, old, expected).await
    }
    // None is a create-only operation, even if a new file appears during the copy.
    pub async fn upload_checked(
        &self,
        local: &Path,
        remote: &str,
        old: Option<Attr>,
        expected: Option<(Hash, Hash)>,
    ) -> Res<Hash> {
        self.checkpoint().await?;
        if old.as_ref().is_some_and(|a| !a.file_type().is_file()) {
            return Err("El destino es una carpeta o un enlace.".into());
        }
        if expected.is_some() && old.is_none() {
            return Err(CONFLICT.into());
        }
        if old.is_some() && !self.atomic {
            return Err(
                "El servidor no admite reemplazo seguro por SFTP. Guarda con otro nombre.".into(),
            );
        }
        let (tmp, h) = self.stage(remote).await?;
        let result = async {
            let sent = self.upload_blocks(&h, local).await;
            self.client.close(&h).await.map_err(explain)?;
            let sent = sent?;
            self.checkpoint().await?;
            if let Some((base, local_hash)) = expected {
                if sent != local_hash {
                    return Err("El editor volvió a guardar. Reintenta la sincronización.".into());
                }
                if self.copy_to(remote, tokio::io::sink()).await? != base {
                    return Err(CONFLICT.into());
                }
            }
            if let Some(before) = &old {
                let mut permissions = Attr::empty();
                permissions.permissions = Some(before.permissions.unwrap_or(0o600) & 0o777);
                self.client
                    .setstat(&tmp, permissions)
                    .await
                    .map_err(explain)?;
            }
            self.publish_remote(&tmp, remote, old).await?;
            Ok(sent)
        }
        .await;
        if result.is_err() {
            let _ = self.client.remove(&tmp).await;
        }
        result
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
#[ignore = "Necesita una sesión SSH local temporal con SFTP"]
async fn local_ssh_channel() {
    let socket = std::env::var("PUERTO_SFTP_FIXTURE").unwrap();
    let remote = Remote::connect(&socket).await.unwrap();
    let file = format!("puerto-test-{}.txt", Uuid::new_v4());
    let local = std::env::temp_dir().join(&file);
    let root = remote.scan(".").await.unwrap().path;
    let target = join(&root, &file).unwrap();
    fs::write(&local, b"prueba 001").unwrap();
    let first = remote.upload(&local, &target, None).await.unwrap();
    let other = local.with_extension("download");
    assert_eq!(
        remote.download(&target, &other, false).await.unwrap(),
        first
    );
    fs::write(&local, b"prueba 002").unwrap();
    let updated = Sha256::digest(b"prueba 002").into();
    assert_eq!(
        remote
            .upload(&local, &target, Some((first, updated)))
            .await
            .unwrap(),
        updated
    );
    assert_eq!(
        remote.download(&target, &other, true).await.unwrap(),
        updated
    );
    let item = remote
        .scan(&root)
        .await
        .unwrap()
        .entries
        .into_iter()
        .find(|e| e.name == file)
        .unwrap();
    remote.remove(&root, &item).await.unwrap();
    assert!(remote.attrs(&target).await.unwrap().is_none());
    fs::remove_file(other).unwrap();
    fs::remove_file(local).unwrap();
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn browser_close_reaps_all_channels() {
    let view = Browser::new("panel".into(), "local-fixture".into());
    let a = view.connect().await.unwrap();
    let b = view.connect().await.unwrap();
    let pids = [a.process.pid, b.process.pid];
    drop(a);
    assert_eq!(view.children.lock().unwrap().len(), 1);
    view.close();
    assert!(view.children.lock().unwrap().is_empty());
    assert!(view.connect().await.is_err());
    assert!(b.scan(".").await.is_err());
    for pid in pids {
        assert_eq!(
            unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn copy_without_server_extension() {
    let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let mut remote = Remote::local().await;
    remote.copy_data = false;
    let bytes: Vec<_> = (0..860_021).map(|i| (i % 191) as u8).collect();
    let source = dir.join("original");
    let dest = dir.join("dest");
    fs::write(&source, &bytes).unwrap();
    fs::write(&dest, b"old").unwrap();
    let entry = remote
        .children(dir.to_str().unwrap())
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.name == "original")
        .unwrap();
    let target = dest.to_str().unwrap();
    let path = source.to_str().unwrap();
    assert!(remote
        .copy_remote(path, &entry, target, None)
        .await
        .is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"old");
    remote
        .copy_remote(path, &entry, target, remote.attrs(target).await.unwrap())
        .await
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), bytes);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_dir_all(dir).unwrap();
}
