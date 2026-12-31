use super::*;
use russh::{
    client,
    keys::{
        self,
        agent::{client::AgentClient, AgentIdentity},
        HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
    },
    ChannelMsg, MethodKind,
};
use sha2::{Digest, Sha256};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::{net::TcpListener, task::JoinSet, time::timeout};

pub struct Host {
    label: String,
    file: PathBuf,
    app: Option<tauri::AppHandle>,
}
impl Host {
    fn new(app: Option<tauri::AppHandle>, dir: PathBuf, host: &str, port: u16) -> Self {
        let label = format!("[{}]:{}", host.to_ascii_lowercase(), port);
        let name: String = Sha256::digest(label.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let file = dir.join(format!("{name}.sha256"));
        Self { app, label, file }
    }
}
impl client::Handler for Host {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        match fs::read_to_string(&self.file) {
            Ok(pin) if pin == fingerprint => return Ok(true),
            Ok(_) => {
                if let Some(app) = &self.app {
                    app.dialog().message(format!("La huella de {} cambió. Se bloqueó la conexión. Verifica el cambio con el administrador antes de eliminar el registro {}.",self.label,self.file.display()))
                        .title("Puerto · Clave de servidor distinta").kind(MessageDialogKind::Error).show(|_|{});
                }
                return Ok(false);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let Some(app) = self.app.clone() else {
            return Ok(false);
        };
        let message=format!("Primera conexión a {}.\n\nHuella del servidor\n{fingerprint}\n\nComprueba esta huella con el administrador antes de confiar en el servidor.",self.label);
        let accepted = tokio::task::spawn_blocking(move || {
            app.dialog()
                .message(message)
                .title("Puerto · Verificar servidor SSH")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Confiar y conectar".into(),
                    "Cancelar".into(),
                ))
                .blocking_show()
        })
        .await
        .unwrap_or(false);
        if !accepted {
            return Ok(false);
        }
        // Do not replace a pin created by another tab during confirmation.
        fs::create_dir_all(self.file.parent().unwrap())?;
        fs::File::create_new(&self.file)?.write_all(fingerprint.as_bytes())?;
        Ok(true)
    }
}

struct Console<'a> {
    out: &'a Channel<String>,
    input: queue::Receiver<String>,
}
impl Console<'_> {
    fn send(&self, data: impl AsRef<[u8]>) -> Res<()> {
        self.out.send(STANDARD.encode(data)).map_err(err)
    }
    async fn ask(&mut self, question: &str) -> Res<Zeroizing<String>> {
        let question: String = question
            .chars()
            .filter(|c| !c.is_control())
            .take(500)
            .collect();
        self.send(question)?;
        let mut answer = Zeroizing::new(String::new());
        while let Some(data) = self.input.recv().await {
            let data = Zeroizing::new(data);
            for ch in data.chars() {
                match ch {
                    '\r' | '\n' => {
                        self.send("\r\n")?;
                        return Ok(answer);
                    }
                    '\x03' | '\x1b' => return Err("Conexión cancelada.".into()),
                    '\x08' | '\x7f' => {
                        answer.pop();
                    }
                    c if !c.is_control() && answer.len() < 4096 => answer.push(c),
                    _ => (),
                }
            }
        }
        Err("Sesión cerrada.".into())
    }
}

async fn authenticate(
    ssh: &mut client::Handle<Host>,
    p: &Profile,
    secret: Option<Zeroizing<Vec<u8>>>,
    terminal: &mut Console<'_>,
) -> Res<()> {
    let user = if p.user.is_empty() {
        std::env::var("USERNAME").map_err(err)?
    } else {
        p.user.clone()
    };
    let mut result = ssh.authenticate_none(&user).await.map_err(err)?;
    if result.success() {
        return Ok(());
    }
    if !p.key.is_empty() {
        let file = if let Some(name) = p.key.strip_prefix("~/") {
            PathBuf::from(std::env::var_os("USERPROFILE").ok_or("Falta USERPROFILE.")?).join(name)
        } else {
            PathBuf::from(&p.key)
        };
        let private = match keys::load_secret_key(&file, None) {
            Ok(k) => k,
            Err(keys::Error::KeyIsEncrypted) => {
                let pass = terminal.ask("Frase de paso de la clave privada: ").await?;
                keys::load_secret_key(&file, Some(&pass)).map_err(err)?
            }
            Err(e) => return Err(format!("No se pudo abrir la clave privada. {e}")),
        };
        let hash = ssh.best_supported_rsa_hash().await.map_err(err)?.flatten();
        result = ssh
            .authenticate_publickey(&user, PrivateKeyWithHashAlg::new(Arc::new(private), hash))
            .await
            .map_err(err)?;
        if result.success() {
            return Ok(());
        }
    } else if secret.is_none() {
        let pipe = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent");
        if let Ok(Ok(mut agent)) = timeout(Duration::from_secs(2), pipe).await {
            if let Ok(Ok(keys)) = timeout(Duration::from_secs(3), agent.request_identities()).await
            {
                let hash = ssh.best_supported_rsa_hash().await.map_err(err)?.flatten();
                for identity in keys.into_iter().take(4) {
                    let AgentIdentity::PublicKey { key, .. } = identity else {
                        continue;
                    };
                    result = ssh
                        .authenticate_publickey_with(&user, key, hash, &mut agent)
                        .await
                        .map_err(err)?;
                    if result.success() {
                        return Ok(());
                    }
                    if matches!(
                        result,
                        client::AuthResult::Failure {
                            partial_success: true,
                            ..
                        }
                    ) {
                        break;
                    }
                }
            }
        }
    }
    let allows = |r: &client::AuthResult, m| matches!(r,client::AuthResult::Failure{remaining_methods,..} if remaining_methods.contains(&m));
    let mut saved = secret;
    for _ in 0..3 {
        if !allows(&result, MethodKind::Password) {
            break;
        }
        let pass = match saved.take() {
            Some(bytes) => Zeroizing::new(std::str::from_utf8(&bytes).map_err(err)?.to_owned()),
            None => {
                terminal
                    .ask(&format!("Contraseña de {user}@{}: ", p.host))
                    .await?
            }
        };
        result = ssh
            .authenticate_password(&user, pass.as_str())
            .await
            .map_err(err)?;
        if result.success() {
            return Ok(());
        }
        if matches!(
            result,
            client::AuthResult::Failure {
                partial_success: true,
                ..
            }
        ) {
            break;
        }
        terminal.send("Contraseña rechazada.\r\n")?;
    }
    if allows(&result, MethodKind::KeyboardInteractive) {
        use client::KeyboardInteractiveAuthResponse::*;
        let mut step = ssh
            .authenticate_keyboard_interactive_start(user, None)
            .await
            .map_err(err)?;
        loop {
            match step {
                Success => return Ok(()),
                Failure { .. } => break,
                InfoRequest {
                    instructions,
                    prompts,
                    ..
                } => {
                    let mut responses = Vec::new();
                    for prompt in prompts {
                        let text = terminal
                            .ask(&format!("{instructions} {}", prompt.prompt))
                            .await?;
                        responses.push(text.to_string());
                    }
                    step = ssh
                        .authenticate_keyboard_interactive_respond(responses)
                        .await
                        .map_err(err)?;
                }
            }
        }
    }
    Err("Autenticación rechazada. Revisa el usuario, la contraseña o la clave privada.".into())
}

async fn open(host: Host, p: &Profile) -> Res<client::Handle<Host>> {
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.keepalive_max = 3;
    let stream = timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((p.host.as_str(), p.port.unwrap_or(22))),
    )
    .await
    .map_err(|_| "Conexión agotada.")?
    .map_err(err)?;
    timeout(
        Duration::from_secs(150),
        client::connect_stream(Arc::new(config), stream, host),
    )
    .await
    .map_err(|_| "Tiempo agotado al verificar el servidor.")?
    .map_err(err)
}

async fn forward(ssh: Socket, listener: TcpListener, t: Tunnel) -> Res<()> {
    let mut peers = JoinSet::new();
    loop {
        tokio::select! {
            _=peers.join_next(),if !peers.is_empty()=>{},
            next=listener.accept(), if peers.len()<64=>{
                let (mut local,addr)=next.map_err(err)?;
                let ssh=ssh.clone();
                let host=t.host.clone();
                peers.spawn(async move{
                    if let Ok(ch)=ssh.channel_open_direct_tcpip(host,u32::from(t.remote),addr.ip().to_string(),u32::from(addr.port())).await{
                        let _=tokio::io::copy_bidirectional(&mut local,&mut ch.into_stream()).await;
                    }
                });
            }
        }
    }
}
pub(super) async fn run(
    state: &Sessions,
    id: u32,
    app: tauri::AppHandle,
    p: Profile,
    secret: Option<Zeroizing<Vec<u8>>>,
    input: queue::Receiver<String>,
    mut dimensions: watch::Receiver<(u16, u16)>,
    out: &Channel<String>,
) -> Res<u32> {
    let mut terminal = Console { input, out };
    terminal.send(format!("Conectando a {}…\r\n", p.host))?;
    let host = Host::new(
        Some(app.clone()),
        app.path().app_data_dir().map_err(err)?.join("hosts"),
        &p.host,
        p.port.unwrap_or(22),
    );
    let mut client = open(host, &p).await?;
    authenticate(&mut client, &p, secret, &mut terminal).await?;
    let ssh = Arc::new(client);
    let mut tunnel = JoinSet::new();
    if let Some(t) = p.tunnel {
        let listener = TcpListener::bind(("127.0.0.1", t.local))
            .await
            .map_err(err)?;
        tunnel.spawn(forward(ssh.clone(), listener, t));
    }
    let mut channel = ssh.channel_open_session().await.map_err(err)?;
    let (cols, rows) = *dimensions.borrow_and_update();
    channel
        .request_pty(true, "xterm-256color", cols.into(), rows.into(), 0, 0, &[])
        .await
        .map_err(err)?;
    channel.request_shell(true).await.map_err(err)?;
    state
        .0
        .lock()
        .map_err(err)?
        .get_mut(&id)
        .ok_or("Sesión cerrada.")?
        .socket = Some(ssh);
    let mut code = 0;
    loop {
        tokio::select! {
            m=channel.wait()=>match m {
                Some(ChannelMsg::Data{data}|ChannelMsg::ExtendedData{data,..})=>terminal.send(data)?,
                Some(ChannelMsg::ExitStatus{exit_status})=>code=exit_status,
                Some(ChannelMsg::Failure)=>return Err("El servidor rechazó la terminal.".into()),
                Some(ChannelMsg::Close)|None=>break,
                _=>{}
            },
            changed=dimensions.changed()=>{
                if changed.is_err(){break}
                let (cols,rows)=*dimensions.borrow_and_update();
                channel.window_change(cols.into(),rows.into(),0,0).await.map_err(err)?;
            },
            key=terminal.input.recv()=>match key{
                Some(value)=>channel.data_bytes(value.into_bytes()).await.map_err(err)?,
                None=>break
            },
            _=tunnel.join_next(),if !tunnel.is_empty()=>return Err("Se cerró el túnel local.".into())
        }
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Servidor temporal de tests/windows_ssh.py"]
    async fn windows_ssh_sftp() {
        let p = Profile {
            host: "127.0.0.1".into(),
            user: "puerto-test".into(),
            port: Some(std::env::var("PUERTO_TEST_PORT").unwrap().parse().unwrap()),
            ..Default::default()
        };
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let host = || Host::new(None, root.clone(), &p.host, p.port.unwrap());
        fs::write(host().file, "changed").unwrap();
        assert!(open(host(), &p).await.is_err());
        fs::write(host().file, std::env::var("PUERTO_TEST_PIN").unwrap()).unwrap();
        let mut handle = open(host(), &p).await.unwrap();
        let out = Channel::new(|_| Ok(()));
        let (_tx, input) = queue::channel(4);
        let mut console = Console { out: &out, input };
        authenticate(
            &mut handle,
            &p,
            Some(Zeroizing::new("prueba-ñ ! 27".as_bytes().to_vec())),
            &mut console,
        )
        .await
        .unwrap();
        let ssh = Arc::new(handle);
        let mut shell = ssh.channel_open_session().await.unwrap();
        shell
            .request_pty(true, "xterm", 80, 24, 0, 0, &[])
            .await
            .unwrap();
        shell.request_shell(true).await.unwrap();
        loop {
            match shell.wait().await.unwrap() {
                ChannelMsg::Data { data } => {
                    assert!(String::from_utf8_lossy(&data).contains("SSH_OK"));
                    break;
                }
                ChannelMsg::Failure | ChannelMsg::Close => panic!("terminal rechazada"),
                _ => (),
            }
        }
        let view = remote::Browser::new("test".into(), ssh.clone());
        let a = view.connect().await.unwrap();
        let b = view.connect().await.unwrap();
        let dir = a.scan(".").await.unwrap().path;
        let target = remote::join(&dir, "prueba con ñ.txt").unwrap();
        let local = root.join("local.txt");
        let copy = root.join("copia.txt");
        let data = vec![45u8; 512345];
        fs::write(&local, &data).unwrap();
        let hash = a.upload(&local, &target, None).await.unwrap();
        assert_eq!(hash, b.download(&target, &copy, false).await.unwrap());
        assert_eq!(fs::read(&copy).unwrap(), data);
        assert!(b.download(&target, &copy, false).await.is_err());
        assert_eq!(hash, b.download(&target, &copy, true).await.unwrap());
        files::verify_windows_tree(&a, &b, &dir, &root).await;
        view.close();
        assert!(a.scan(".").await.is_err());
        assert!(!ssh.is_closed());
        ssh.disconnect(russh::Disconnect::ByApplication, "", "")
            .await
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
