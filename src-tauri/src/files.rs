// OpenSSH handles SFTP. The only transport allowed is the existing SSH control socket.
use super::*;
use std::process::{Command, Stdio};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
fn connection(state: &Sessions, id: u32) -> Res<Command> {
    let socket = state
        .0
        .lock()
        .map_err(err)?
        .get(&id)
        .and_then(|s| s.socket.clone())
        .ok_or("Se cerró la conexión SSH.")?;
    if !std::path::Path::new(&socket).exists() {
        return Err("Termina de iniciar sesión en SSH y pulsa Actualizar.".into());
    }
    let mut cmd = Command::new("/usr/bin/sftp");
    cmd.args([
        "-q",
        "-F",
        "/dev/null",
        "-o",
        "ProxyCommand=/usr/bin/false",
        "-o",
        &format!("ControlPath={socket}"),
        "-b",
        "-",
        "localhost",
    ]);
    Ok(cmd)
}
fn batch(mut cmd: Command, text: &str) -> Res<String> {
    let mut child = cmd
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(err)?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .map_err(err)?;
    let out = child.wait_with_output().map_err(err)?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(if msg.trim().is_empty() {
            "No se pudo abrir SFTP en esta sesión.".into()
        } else {
            msg.trim().to_owned()
        });
    }
    String::from_utf8(out.stdout).map_err(err)
}
fn quote(path: &str) -> Res<String> {
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err("Ruta no compatible con SFTP.".into());
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}
fn name_of(path: &str) -> Res<&str> {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Nombre no válido.")?;
    if name.contains(['*', '?', '[', ']', '\\']) || name.trim() != name {
        return Err("El nombre contiene caracteres especiales no admitidos.".into());
    }
    Ok(name)
}
#[derive(Serialize, Debug)]
pub struct Entry {
    name: String,
    dir: bool,
    bytes: u64,
    link: bool,
}
#[derive(Serialize)]
pub struct Listing {
    path: String,
    entries: Vec<Entry>,
}
fn entry(line: &str) -> Option<Entry> {
    let mut rest = line;
    let mut fields = vec![];
    for _ in 0..8 {
        let (field, tail) = rest.split_once(char::is_whitespace)?;
        fields.push(field);
        rest = tail.trim_start();
    }
    if rest.is_empty() || rest.contains('/') || matches!(rest, "." | "..") {
        return None;
    }
    let mode = fields[0];
    if !mode.starts_with(['d', '-', 'l']) {
        return None;
    }
    Some(Entry {
        name: rest.into(),
        dir: mode.starts_with('d'),
        bytes: fields[4].parse().ok()?,
        link: mode.starts_with('l'),
    })
}
fn scan(cmd: Command, path: &str) -> Res<Listing> {
    let response = batch(cmd, &format!("cd {}\npwd\nls -lan\n", quote(path)?))?;
    let mut lines = response.lines();
    let path = lines
        .find_map(|s| s.strip_prefix("Remote working directory: "))
        .ok_or("No se pudo leer la ruta remota.")?
        .to_string();
    let mut entries: Vec<_> = lines.filter_map(entry).collect();
    entries.sort_by_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok(Listing { path, entries })
}
#[tauri::command]
pub async fn list(state: State<'_, Sessions>, id: u32, path: String) -> Res<Listing> {
    let cmd = connection(&state, id)?;
    tauri::async_runtime::spawn_blocking(move || scan(cmd, &path))
        .await
        .map_err(err)?
}
fn put(local: &str, dir: &str) -> Res<String> {
    let name = name_of(local)?;
    Ok(format!(
        "cd {}\nput {} {}\n",
        quote(dir)?,
        quote(local)?,
        quote(&format!("./{name}"))?
    ))
}
fn get(remote: &str, local: &str) -> Res<String> {
    name_of(remote)?;
    Ok(format!("get {} {}\n", quote(remote)?, quote(local)?))
}
#[tauri::command]
pub async fn upload(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    paths: Vec<String>,
) -> Res<usize> {
    let cmd = connection(&state, id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let paths = if paths.is_empty() {
            app.dialog()
                .file()
                .set_title("Subir por SFTP")
                .blocking_pick_files()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.to_string())
                .collect()
        } else {
            paths
        };
        if paths.is_empty() {
            return Ok(0);
        }
        let mut script = String::new();
        for p in &paths {
            if !std::path::Path::new(p).is_file() {
                return Err("Selecciona solo archivos.".into());
            }
            script.push_str(&put(p, &dir)?);
        }
        if !app
            .dialog()
            .message(format!(
                "¿Subir a {dir}? Se reemplazarán los archivos con el mismo nombre.\n\n{}",
                paths.join("\n")
            ))
            .title("Subir por SFTP")
            .buttons(MessageDialogButtons::OkCancel)
            .blocking_show()
        {
            return Ok(0);
        }
        batch(cmd, &script)?;
        Ok(paths.len())
    })
    .await
    .map_err(err)?
}
#[tauri::command]
pub async fn download(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    path: String,
) -> Res<bool> {
    let cmd = connection(&state, id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .set_file_name(name_of(&path)?)
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let dest = file.into_path().map_err(err)?;
        let tmp = dest.with_file_name(format!(".puerto-{}.part", Uuid::new_v4()));
        let result = batch(cmd, &get(&path, tmp.to_str().ok_or("Ruta no válida.")?)?)
            .and_then(|_| fs::rename(&tmp, &dest).map_err(err));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map(|_| true)
    })
    .await
    .map_err(err)?
}
#[cfg(test)]
mod tests {
    use super::*;
    fn direct() -> Command {
        let mut cmd = Command::new("/usr/bin/sftp");
        cmd.args(["-q", "-b", "-", "-D", "/usr/libexec/sftp-server"]);
        cmd
    }
    #[test]
    fn file_roundtrip() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let dest = root.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let f = root.join("archivo núm 1.txt");
        fs::write(&f, b"test\x00ok").unwrap();
        batch(
            direct(),
            &put(f.to_str().unwrap(), dest.to_str().unwrap()).unwrap(),
        )
        .unwrap();
        let found = scan(direct(), dest.to_str().unwrap()).unwrap();
        assert_eq!(found.entries.len(), 1);
        assert_eq!(found.entries[0].name, "archivo núm 1.txt");
        assert_eq!(found.entries[0].bytes, 7);
        let out = root.join("check");
        batch(
            direct(),
            &get(
                dest.join(&found.entries[0].name).to_str().unwrap(),
                out.to_str().unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(fs::read(out).unwrap(), b"test\x00ok");
        fs::remove_dir_all(root).unwrap();
        assert!(quote("a\nls").is_err());
    }
}
