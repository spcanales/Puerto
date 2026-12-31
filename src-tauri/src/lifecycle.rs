// Each PTY child is a session leader (portable-pty calls setsid).
// Keep the wait independent of terminal output: a job can inherit the PTY.
use super::*;
use portable_pty::Child;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Condvar,
    },
    time::Duration,
};

pub struct ControlDir(pub String);
impl Drop for ControlDir {
    fn drop(&mut self) {
        // Only the private directory created by start(), including transient
        // OpenSSH control and askpass sockets on unsuccessful logins.
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Session {
    pub master: Box<dyn MasterPty + Send>,
    pub writer: mpsc::SyncSender<Vec<u8>>,
    pub socket: Option<String>,
    pub browser: Option<remote::Browser>,
    pub stop: mpsc::Sender<()>,
    pub closing: bool,
}
impl Session {
    fn request_stop(&mut self) {
        if !self.closing {
            self.closing = true;
            if let Some(view) = &self.browser {
                view.cancel();
            }
            let _ = self.stop.send(());
        }
    }
}

#[derive(Clone, Default)]
pub struct Sessions(
    pub Arc<Mutex<HashMap<u32, Session>>>,
    pub Arc<AtomicBool>,
    Arc<Condvar>,
);
impl Sessions {
    pub fn stop(&self, id: u32) {
        if let Some(s) = self.0.lock().unwrap().get_mut(&id) {
            s.request_stop();
        }
    }
    pub fn shutting_down(&self) -> bool {
        self.1.load(Ordering::Acquire)
    }
    pub fn shutdown(&self) {
        self.1.store(true, Ordering::Release);
        let mut map = self.0.lock().unwrap();
        for s in map.values_mut() {
            s.request_stop();
        }
        // Supervisors finish in parallel, including when several tabs share a window.
        let _wait = self
            .2
            .wait_timeout_while(map, Duration::from_secs(4), |m| !m.is_empty())
            .unwrap();
    }
    pub fn supervise(
        &self,
        id: u32,
        stop: mpsc::Receiver<()>,
        mut child: Box<dyn Child + Send + Sync>,
        dir: Option<ControlDir>,
    ) -> u32 {
        let sid = child.process_id().map(|v| v as i32);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break child.wait().ok(),
                Ok(None) => {}
            }
            if matches!(
                stop.recv_timeout(Duration::from_millis(150)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                continue;
            }
            break None;
        };
        let browser = {
            let mut map = self.0.lock().unwrap();
            let s = map.get_mut(&id).unwrap();
            s.closing = true;
            s.browser.take()
        };
        if let Some(b) = browser {
            b.close();
        }
        if let Some(pid) = sid {
            terminate_jobs(pid, status.is_none());
        } else if status.is_none() {
            let _ = child.kill();
        }
        let code = status
            .or_else(|| child.wait().ok())
            .map(|s| s.exit_code())
            .unwrap_or(1);
        drop(dir);
        self.0.lock().unwrap().remove(&id);
        self.2.notify_all();
        code
    }
}

#[cfg(target_os = "linux")]
fn session_members(sid: i32) -> Vec<i32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| pid > 1 && unsafe { libc::getsid(pid) } == sid)
        .collect()
}
#[cfg(target_os = "macos")]
fn session_members(sid: i32) -> Vec<i32> {
    // A shell can place each job into a separate process group. Restrict signals
    // to this PTY's private session, including foreground and background jobs.
    let mut pids = vec![0i32; 4096];
    loop {
        let n = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (pids.len() * size_of::<i32>()) as i32,
            )
        };
        if n <= 0 {
            return Vec::new();
        }
        if (n as usize) < pids.len() {
            pids.truncate(n as usize);
            break;
        }
        pids.resize(pids.len() * 2, 0);
    }
    pids.retain(|&pid| pid > 1 && unsafe { libc::getsid(pid) } == sid);
    pids
}
fn terminate_jobs(sid: i32, leader_pending: bool) {
    if sid <= 1 || unsafe { libc::getsid(0) } == sid {
        return;
    }
    for (sig, grace) in [
        (libc::SIGHUP, 100),
        (libc::SIGTERM, 100),
        (libc::SIGKILL, 0),
    ] {
        let mut targets = session_members(sid);
        if leader_pending && !targets.contains(&sid) {
            targets.push(sid);
        }
        if targets.is_empty() {
            break;
        }
        for pid in targets {
            // Check again after enumeration. The unreaped leader cannot be reused.
            if (pid == sid && leader_pending) || unsafe { libc::getsid(pid) } == sid {
                unsafe {
                    libc::kill(pid, sig);
                }
            }
        }
        if grace > 0 {
            thread::sleep(Duration::from_millis(grace));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn start_fixture(
        reg: &Sessions,
        id: u32,
        tmp: &std::path::Path,
    ) -> (i32, i32, thread::JoinHandle<u32>) {
        let pair = native_pty_system().openpty(size(80, 25)).unwrap();
        let mut cmd = CommandBuilder::new("/bin/sh");
        let root = tmp.join(id.to_string());
        fs::create_dir(&root).unwrap();
        let file = root.join("job");
        cmd.cwd(&root);
        cmd.args([
            "-f",
            "-c",
            "trap '' HUP TERM; /bin/sleep 30 & echo $! > job; wait",
        ]);
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let pid = child.process_id().unwrap() as i32;
        assert_eq!(unsafe { libc::getsid(pid) }, pid);
        let (tx, rx) = mpsc::channel();
        reg.0.lock().unwrap().insert(
            id,
            Session {
                master: pair.master,
                writer: mpsc::sync_channel(1).0,
                socket: None,
                browser: None,
                stop: tx,
                closing: false,
            },
        );
        let state = reg.clone();
        let join = thread::spawn(move || {
            state.supervise(
                id,
                rx,
                child,
                Some(ControlDir(root.to_str().unwrap().into())),
            )
        });
        for _ in 0..100 {
            if let Some(job) = fs::read_to_string(&file)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                return (pid, job, join);
            }
            thread::sleep(Duration::from_millis(15));
        }
        reg.shutdown();
        panic!("La sesión de prueba no inició")
    }
    fn gone(pid: i32) -> bool {
        unsafe {
            libc::kill(pid, 0) == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }
    #[test]
    fn close_tab_then_app_reaps_leaders_and_jobs() {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&tmp).unwrap();
        let reg = Sessions::default();
        let (a, job_a, ta) = start_fixture(&reg, 1, &tmp);
        let (b, job_b, tb) = start_fixture(&reg, 2, &tmp);
        reg.stop(1);
        reg.stop(1);
        ta.join().unwrap();
        let second_alive = !gone(b) && !gone(job_b);
        reg.shutdown();
        tb.join().unwrap();
        assert!(second_alive);
        assert!(reg.0.lock().unwrap().is_empty());
        for pid in [a, b, job_a, job_b] {
            for _ in 0..100 {
                if gone(pid) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(gone(pid), "Proceso retenido {pid}");
        }
        fs::remove_dir(tmp).unwrap();
    }
    #[tokio::test]
    #[ignore = "Necesita la sesión temporal de tests/sftp_local.py"]
    async fn local_ssh_channel_real_tab() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let socket = format!("/tmp/puerto-{}", Uuid::new_v4());
        fs::create_dir(&socket).unwrap();
        let path = format!("{socket}/s");
        let pair = native_pty_system().openpty(size(80, 24)).unwrap();
        let mut cmd = CommandBuilder::new("/usr/bin/ssh");
        let key = std::env::var("PUERTO_TEST_IDENTITY").unwrap();
        let known = std::env::var("PUERTO_TEST_KNOWN").unwrap();
        let port = std::env::var("PUERTO_TEST_PORT").unwrap();
        cmd.args([
            "-F",
            "/dev/null",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("UserKnownHostsFile={known}"),
        ]);
        cmd.args(
            Profile {
                host: "127.0.0.1".into(),
                port: Some(port.parse().unwrap()),
                key,
                ..Default::default()
            }
            .args(&path)
            .unwrap(),
        );
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let pid = child.process_id().unwrap() as i32;
        let reg = Sessions::default();
        let (tx, rx) = mpsc::channel();
        let view = remote::Browser::new("files".into(), path.clone());
        reg.0.lock().unwrap().insert(
            1,
            Session {
                master: pair.master,
                writer: mpsc::sync_channel(1).0,
                socket: Some(path.clone()),
                browser: Some(view.clone()),
                stop: tx,
                closing: false,
            },
        );
        let owner = reg.clone();
        let handle = thread::spawn(move || owner.supervise(1, rx, child, Some(ControlDir(socket))));
        for _ in 0..150 {
            if std::path::Path::new(&path).exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let channel = view.connect().await.unwrap();
        channel.scan(".").await.unwrap();
        view.close();
        assert!(!gone(pid));
        assert!(channel.scan(".").await.is_err());
        let second = remote::Browser::new("other".into(), path.clone());
        reg.0.lock().unwrap().get_mut(&1).unwrap().browser = Some(second.clone());
        let again = second.connect().await.unwrap();
        again.scan(".").await.unwrap();
        reg.stop(1);
        handle.join().unwrap();
        assert!(gone(pid));
        assert!(!std::path::Path::new(&path).exists());
        assert!(again.scan(".").await.is_err());
        fs::remove_dir(root).unwrap();
    }
}
