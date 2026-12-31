use super::*;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Condvar,
    },
    time::Duration,
};
use tokio::sync::{mpsc as queue, watch};
use windows_sys::Win32::System::JobObjects::*;
use zeroize::Zeroizing;
pub mod editor;
mod ssh;
pub mod vault;
pub type Socket = Arc<russh::client::Handle<ssh::Host>>;
pub fn system_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
}
enum Input {
    Local(Box<dyn MasterPty + Send>, mpsc::SyncSender<Vec<u8>>),
    Remote(queue::Sender<String>, watch::Sender<(u16, u16)>),
}
pub struct Session {
    pub socket: Option<Socket>,
    pub browser: Option<remote::Browser>,
    pub closing: bool,
    input: Input,
    stop: watch::Sender<bool>,
}
impl Session {
    pub fn write(&self, text: String) -> Res<()> {
        if self.closing {
            return Err("Sesión finalizada.".into());
        }
        match &self.input {
            Input::Local(_, tx) => tx.try_send(text.into_bytes()).map_err(err),
            Input::Remote(tx, _) => tx.try_send(text).map_err(err),
        }
    }
    pub fn resize(&self, s: PtySize) -> Res<()> {
        match &self.input {
            Input::Local(pty, _) => pty.resize(s).map_err(err),
            Input::Remote(_, tx) => {
                tx.send_replace((s.cols, s.rows));
                Ok(())
            }
        }
    }
    fn stop(&mut self) {
        self.closing = true;
        if let Some(b) = &self.browser {
            b.cancel();
        }
        self.stop.send_replace(true);
    }
}

#[derive(Default, Clone)]
pub struct Sessions(
    pub Arc<Mutex<HashMap<u32, Session>>>,
    Arc<AtomicBool>,
    Arc<Condvar>,
);
impl Sessions {
    pub fn stop(&self, id: u32) {
        if let Some(s) = self.0.lock().unwrap().get_mut(&id) {
            s.stop()
        }
    }
    fn finish(&self, id: u32) {
        let session = self.0.lock().unwrap().remove(&id);
        if let Some(b) = session.and_then(|s| s.browser) {
            b.close()
        }
        self.2.notify_all();
    }
    pub fn shutdown(&self) {
        self.1.store(true, Ordering::Release);
        let mut map = self.0.lock().unwrap();
        for s in map.values_mut() {
            s.stop()
        }
        let _wait = self
            .2
            .wait_timeout_while(map, Duration::from_secs(4), |m| !m.is_empty())
            .unwrap();
    }
    pub fn start(
        &self,
        app: tauri::AppHandle,
        id: u32,
        profile: Option<Profile>,
        secret: Option<Zeroizing<Vec<u8>>>,
        s: PtySize,
        out: Channel<String>,
    ) -> Res<()> {
        let mut map = self.0.lock().map_err(err)?;
        if self.1.load(Ordering::Acquire) || map.contains_key(&id) {
            return Err("Sesión no disponible.".into());
        }
        let (stop, mut stopped) = watch::channel(false);
        let state = self.clone();
        if let Some(p) = profile {
            let (tx, rx) = queue::channel(256);
            let (size_tx, size_rx) = watch::channel((s.cols, s.rows));
            map.insert(
                id,
                Session {
                    socket: None,
                    browser: None,
                    closing: false,
                    input: Input::Remote(tx, size_tx),
                    stop,
                },
            );
            tauri::async_runtime::spawn(async move {
                let result = tokio::select! {
                    _=stopped.changed()=>Ok(0),
                    r=ssh::run(&state,id,app,p,secret,rx,size_rx,&out)=>r
                };
                let socket = state
                    .0
                    .lock()
                    .unwrap()
                    .get(&id)
                    .and_then(|s| s.socket.clone());
                if let Some(ssh) = socket {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(2),
                        ssh.disconnect(russh::Disconnect::ByApplication, "", ""),
                    )
                    .await;
                }
                state.finish(id);
                let code = result.unwrap_or_else(|e| {
                    let _ = out.send(STANDARD.encode(format!("\r\nSSH · {e}\r\n")));
                    1
                });
                let _ = out.send(format!("!{code}"));
            });
        } else {
            let pair = native_pty_system().openpty(s).map_err(err)?;
            let mut reader = pair.master.try_clone_reader().map_err(err)?;
            let mut writer = pair.master.take_writer().map_err(err)?;
            let mut cmd =
                CommandBuilder::new(system_dir().join(r"WindowsPowerShell\v1.0\powershell.exe"));
            cmd.arg("-NoLogo");
            cmd.cwd(std::env::var_os("USERPROFILE").ok_or("Falta USERPROFILE.")?);
            cmd.env("TERM", "xterm-256color");
            cmd.env("TERM_PROGRAM", "Puerto");
            let mut child = pair.slave.spawn_command(cmd).map_err(err)?;
            drop(pair.slave);
            let job = match job_for(child.as_ref()) {
                Ok(job) => job,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            };
            let (tx, rx) = mpsc::sync_channel(256);
            map.insert(
                id,
                Session {
                    socket: None,
                    browser: None,
                    closing: false,
                    input: Input::Local(pair.master, tx),
                    stop,
                },
            );
            thread::spawn(move || {
                for data in rx {
                    if writer.write_all(&data).is_err() {
                        break;
                    }
                }
            });
            let client = out.clone();
            let owner = self.clone();
            let output_thread = thread::spawn(move || {
                let mut buf = [0u8; 16384];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if client.send(STANDARD.encode(&buf[..n])).is_err() {
                        owner.stop(id);
                        break;
                    }
                }
            });
            thread::spawn(move || {
                while !*stopped.borrow() && matches!(child.try_wait(), Ok(None)) {
                    thread::sleep(Duration::from_millis(70));
                }
                drop(job);
                let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
                state.finish(id);
                let _ = output_thread.join();
                let _ = out.send(format!("!{code}"));
            });
        }
        Ok(())
    }
}

// Only this session owns the job handle. Closing it terminates its shell and descendants.
fn job_for(child: &dyn portable_pty::Child) -> Res<OwnedHandle> {
    let process = child
        .as_raw_handle()
        .ok_or("No se encontró el proceso de la terminal.")?;
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(err(std::io::Error::last_os_error()));
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return Err(err(std::io::Error::last_os_error()));
        }
        Ok(job)
    }
}
