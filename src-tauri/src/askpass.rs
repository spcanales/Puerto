// OpenSSH calls the same executable as a small, headless SSH_ASKPASS helper.
// The credential travels over a private, one-shot socket, never in argv or env.
use super::*;
use std::{
    env,
    ffi::{CStr, CString},
    mem::size_of,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
const SOCKET: &str = "PUERTO_ASKPASS_SOCKET";
pub struct Broker {
    endpoint: String,
    control: String,
    listener: UnixListener,
    executable: PathBuf,
    value: Zeroizing<Vec<u8>>,
}
impl Drop for Broker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
    }
}
impl Broker {
    pub fn prepare(
        cmd: &mut CommandBuilder,
        control: &str,
        value: Zeroizing<Vec<u8>>,
        executable: PathBuf,
    ) -> Res<Self> {
        let endpoint = format!("{control}.auth");
        let listener = UnixListener::bind(&endpoint).map_err(err)?;
        listener.set_nonblocking(true).map_err(err)?;
        cmd.env("SSH_ASKPASS", &executable);
        cmd.env("SSH_ASKPASS_REQUIRE", "force");
        cmd.env(SOCKET, &endpoint);
        cmd.args([
            "-o",
            "PreferredAuthentications=password,keyboard-interactive,publickey",
        ]);
        Ok(Self {
            endpoint,
            listener,
            executable,
            value,
            control: control.to_owned(),
        })
    }
    pub fn serve(self, ssh: u32) {
        thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(180)
                && !Path::new(&self.control).exists()
                && Path::new(&self.endpoint).exists()
            {
                match self.listener.accept() {
                    Ok((mut stream, _)) => {
                        if is_ssh_child(&stream, ssh, &self.executable) {
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let _ = stream.write_all(&self.value);
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(45))
                    }
                    Err(_) => break,
                }
            }
        });
    }
}
#[cfg(target_os = "linux")]
fn is_ssh_child(stream: &UnixStream, ssh: u32, expected: &Path) -> bool {
    // Authenticate the live peer using kernel credentials and the SSH child's parent.
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut peer as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0
        || len as usize != size_of::<libc::ucred>()
        || peer.pid <= 0
        || peer.uid != unsafe { libc::geteuid() }
    {
        return false;
    }
    let proc = PathBuf::from(format!("/proc/{}", peer.pid));
    if fs::read_link(proc.join("exe")).as_deref().ok() != Some(expected) {
        return false;
    }
    let Ok(status) = fs::read_to_string(proc.join("status")) else {
        return false;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:")?.trim().parse::<u32>().ok())
        == Some(ssh)
}
#[cfg(target_os = "macos")]
fn is_ssh_child(stream: &UnixStream, ssh: u32, _expected: &Path) -> bool {
    let mut peer: libc::pid_t = 0;
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    // Both values are supplied by the macOS kernel, not by the requesting process.
    unsafe {
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut peer as *mut libc::pid_t).cast(),
            &mut len,
        ) != 0
            || peer <= 0
        {
            return false;
        }
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let len = size_of::<libc::proc_bsdinfo>() as i32;
        libc::proc_pidinfo(
            peer,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            len,
        ) == len
            && info.pbi_ppid == ssh
            && info.pbi_uid == libc::geteuid()
    }
}
fn login_prompt(prompt: &str) -> bool {
    let p = prompt.trim_end().to_ascii_lowercase();
    let who = p
        .strip_suffix("'s password:")
        .or_else(|| p.strip_prefix('(')?.strip_suffix(") password:"));
    who.is_some_and(|v| v.contains('@') && !v.chars().any(|c| c.is_whitespace() || c.is_control()))
}
#[cfg_attr(target_os = "linux", link(name = "bsd"))]
extern "C" {
    fn readpassphrase(
        prompt: *const libc::c_char,
        buf: *mut libc::c_char,
        size: usize,
        flags: libc::c_int,
    ) -> *mut libc::c_char;
}
fn answer(endpoint: &str, prompt: &str) -> std::io::Result<()> {
    let kind = env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    if kind.is_empty() && login_prompt(prompt) {
        if let Ok(stream) = UnixStream::connect(endpoint) {
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut value = Zeroizing::new(Vec::with_capacity(1024));
            stream.take(1024).read_to_end(&mut value)?;
            if !value.is_empty() {
                return std::io::stdout().write_all(&value);
            }
        }
    }
    // Host verification, passphrases, OTP and retries always require the user.
    if kind == "none" {
        eprintln!("{prompt}");
        return Ok(());
    }
    let question = CString::new(prompt)?;
    let mut buf = Zeroizing::new([0u8; 2048]);
    let flags = if kind == "confirm" || prompt.contains("yes/no") {
        3
    } else {
        2
    };
    let response =
        unsafe { readpassphrase(question.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), flags) };
    if response.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    std::io::stdout().write_all(unsafe { CStr::from_ptr(response) }.to_bytes())
}
pub fn handle() {
    if let Ok(path) = env::var(SOCKET) {
        let prompt = env::args().nth(1).unwrap_or_default();
        std::process::exit(if answer(&path, &prompt).is_ok() { 0 } else { 1 });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_peer_requires_parent_and_executable() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let parent = unsafe { libc::getppid() } as u32;
        let this = env::current_exe().unwrap();
        assert!(is_ssh_child(&stream, parent, &this));
        assert!(!is_ssh_child(&stream, std::process::id(), &this));
        assert!(!is_ssh_child(&stream, parent, Path::new("/bin/false")));
    }

    #[test]
    fn password_prompts_only() {
        assert!(login_prompt("tester@example.org's password: "));
        assert!(login_prompt("(tester@host) Password: "));
        for p in [
            "Enter passphrase for key 'foo':",
            "OTP:",
            "Are you sure (yes/no)?",
            "Verification code:",
            "Password expired.",
        ] {
            assert!(!login_prompt(p))
        }
    }
}
#[cfg(test)]
#[test]
#[ignore = "Requiere un servidor de prueba en 127.0.0.1 y una clave de host temporal"]
fn password_ssh_local() {
    let executable = PathBuf::from(env::var("PUERTO_TEST_BIN").unwrap());
    let profile = Profile {
        host: "127.0.0.1".into(),
        user: "puerto-test".into(),
        port: Some(env::var("PUERTO_TEST_PORT").unwrap().parse().unwrap()),
        ..Profile::default()
    };
    for verify in [true, false] {
        let dir = format!("/tmp/puerto-{}", Uuid::new_v4());
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = format!("{dir}/s");
        let pair = native_pty_system().openpty(size(140, 32)).unwrap();
        let mut cmd = CommandBuilder::new("/usr/bin/ssh");
        cmd.args([
            "-F",
            "/dev/null",
            "-o",
            "StrictHostKeyChecking=ask",
            "-o",
            &format!(
                "UserKnownHostsFile={}",
                if verify {
                    env::var("PUERTO_TEST_HOSTS").unwrap()
                } else {
                    format!("{dir}/known")
                }
            ),
        ]);
        let value = "prueba-ñ ! 27";
        let broker = Broker::prepare(
            &mut cmd,
            &path,
            Zeroizing::new(value.as_bytes().to_vec()),
            executable.clone(),
        )
        .unwrap();
        cmd.args(profile.args(&path).unwrap());
        let mut r = pair.master.try_clone_reader().unwrap();
        let mut w = pair.master.take_writer().unwrap();
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        broker.serve(child.process_id().unwrap());
        let (send, recv) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            let mut text = String::new();
            let mut confirmed = false;
            while let Ok(n) = r.read(&mut bytes) {
                if n == 0 {
                    break;
                }
                text.push_str(&String::from_utf8_lossy(&bytes[..n]));
                if !confirmed && text.contains("yes/no") {
                    confirmed = true;
                    if !verify {
                        w.write_all(b"yes\r").unwrap();
                    }
                }
                if text.contains("AUTENTICACION_OK") || text.contains("password:") {
                    break;
                }
            }
            let _ = send.send((text, confirmed));
        });
        let res = recv.recv_timeout(Duration::from_secs(12));
        eprintln!(
            "Host conocido={verify}, sesión iniciada={}",
            res.as_ref()
                .is_ok_and(|(text, _)| text.contains("AUTENTICACION_OK"))
        );
        for _ in 0..40 {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if child.try_wait().unwrap().is_none() {
            let _ = child.kill();
        }
        eprintln!("Cierre de la sesión completado.");
        let _ = fs::remove_dir_all(&dir);
        let (log, confirmed) = res.expect("Sin respuesta del servidor");
        assert!(!log.contains(value));
        assert_eq!(confirmed, !verify);
        assert!(
            log.contains("AUTENTICACION_OK"),
            "No se completó el acceso SSH. {log}"
        );
    }
}
