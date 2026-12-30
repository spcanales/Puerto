use super::*;
use crate::remote::{join, leaf, Entry, Listing, Remote};
use std::path::Path;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub fn socket(state: &Sessions, id: u32) -> Res<String> {
    state
        .0
        .lock()
        .map_err(err)?
        .get(&id)
        .and_then(|s| s.socket.clone())
        .ok_or("Se cerró la sesión SSH.".into())
}
#[tauri::command]
pub async fn list(state: State<'_, Sessions>, id: u32, path: String) -> Res<Listing> {
    Remote::connect(&socket(&state, id)?)
        .await?
        .scan(&path)
        .await
}

#[derive(Serialize, Default, Debug)]
pub struct Report {
    done: usize,
    errors: Vec<String>,
}
impl Report {
    fn record(&mut self, name: &str, result: Res<()>) {
        match result {
            Ok(()) => self.done += 1,
            Err(e) => self.errors.push(format!("{name} · {e}")),
        }
    }
}
fn confirm(app: &tauri::AppHandle, title: &str, message: String, action: &str) -> bool {
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            action.into(),
            "Cancelar".into(),
        ))
        .blocking_show()
}
#[tauri::command]
pub async fn upload(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    paths: Vec<String>,
) -> Res<Report> {
    let socket = socket(&state, id)?;
    let paths = if paths.is_empty() {
        app.dialog()
            .file()
            .set_title("Subir por SFTP")
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.into_path().map_err(err))
            .collect::<Res<Vec<_>>>()?
    } else {
        paths.into_iter().map(PathBuf::from).collect()
    };
    let mut report = Report::default();
    if paths.is_empty() {
        return Ok(report);
    }
    let mut pairs = vec![];
    for local in &paths {
        let name = local
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Nombre no válido.")?;
        let dest = join(&dir, name)?;
        if app.state::<editing::Edits>().active(id, &dest) {
            return Err(format!(
                "{name} está en edición. Finaliza la sincronización antes de reemplazarlo."
            ));
        }
        pairs.push((local, dest));
    }
    if !confirm(
        &app,
        "Subir por SFTP",
        format!(
            "¿Subir a {dir}? Se reemplazarán los archivos con el mismo nombre.\n\n{}",
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        ),
        "Subir",
    ) {
        return Ok(report);
    }
    let remote = Remote::connect(&socket).await?;
    for (local, dest) in pairs {
        report.record(&dest, remote.upload(local, &dest, None).await.map(|_| ()))
    }
    Ok(report)
}
async fn download_into(
    remote: &Remote,
    dir: &str,
    names: &[String],
    dest: &Path,
    single: bool,
) -> Report {
    let mut report = Report::default();
    for name in names {
        let result = async {
            let path = join(dir, name)?;
            let local = if single {
                dest.to_owned()
            } else {
                dest.join(name)
            };
            if !single && local.symlink_metadata().is_ok() {
                return Err("Ya existe en la carpeta local. Se omitió.".into());
            }
            remote.download(&path, &local, single).await?;
            Ok(())
        }
        .await;
        report.record(name, result)
    }
    report
}
#[tauri::command]
pub async fn download(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    names: Vec<String>,
) -> Res<Report> {
    let socket = socket(&state, id)?;
    if names.is_empty() {
        return Ok(Report::default());
    }
    for n in &names {
        leaf(n)?;
    }
    let single = names.len() == 1;
    let selected = if single {
        app.dialog()
            .file()
            .set_file_name(&names[0])
            .blocking_save_file()
    } else {
        app.dialog()
            .file()
            .set_title(format!("Descargar {} archivos en…", names.len()))
            .blocking_pick_folder()
    };
    let Some(file) = selected else {
        return Ok(Report::default());
    };
    let dest = file.into_path().map_err(err)?;
    let remote = Remote::connect(&socket).await?;
    Ok(download_into(&remote, &dir, &names, &dest, single).await)
}
#[tauri::command]
pub async fn delete_files(
    app: tauri::AppHandle,
    state: State<'_, Sessions>,
    id: u32,
    dir: String,
    items: Vec<Entry>,
) -> Res<Report> {
    let socket = socket(&state, id)?;
    let mut report = Report::default();
    if items.is_empty() {
        return Ok(report);
    }
    let mut names = vec![];
    for f in &items {
        let path = join(&dir, &f.name)?;
        if f.dir || f.link {
            return Err("Selecciona solo archivos normales.".into());
        }
        if app.state::<editing::Edits>().active(id, &path) {
            return Err(format!(
                "Finaliza la edición de {} antes de eliminarlo.",
                f.name
            ));
        }
        names.push(f.name.as_str());
    }
    let label = if names.len() == 1 {
        "este archivo".into()
    } else {
        format!("estos {} archivos", names.len())
    };
    let display = names
        .iter()
        .take(10)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let more = if names.len() > 10 {
        format!("\n… y {} más", names.len() - 10)
    } else {
        String::new()
    };
    if !confirm(
        &app,
        "Eliminar del servidor",
        format!("¿Eliminar {label} de {dir}? Esta acción es permanente.\n\n{display}{more}"),
        "Eliminar",
    ) {
        return Ok(report);
    }
    let remote = Remote::connect(&socket).await?;
    for item in items {
        report.record(&item.name, remote.remove(&dir, &item).await)
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn selection_roundtrip() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let dest = root.join("descargas");
        fs::create_dir_all(&dest).unwrap();
        let dir = root.to_str().unwrap();
        let names = vec!["a*[1] ?.txt".to_string(), "á dos.pdf".to_string()];
        let content = vec![31u8; 825_100];
        for n in &names {
            fs::write(root.join(n), &content).unwrap();
        }
        fs::write(root.join("a11 x.txt"), "no tocar").unwrap();
        let remote = Remote::local().await;
        let found = remote.scan(dir).await.unwrap();
        assert_eq!(found.entries.len(), 4);
        let report = download_into(&remote, dir, &names, &dest, false).await;
        assert_eq!(report.done, 2, "{report:?}");
        for name in &names {
            assert_eq!(fs::read(dest.join(name)).unwrap(), content)
        }
        fs::write(dest.join(&names[0]), "original").unwrap();
        let skip = download_into(&remote, dir, &names, &dest, false).await;
        assert_eq!(skip.errors.len(), 2);
        assert_eq!(fs::read(dest.join(&names[0])).unwrap(), b"original");
        for item in &found.entries {
            if names.contains(&item.name) {
                remote.remove(dir, item).await.unwrap();
                assert!(!root.join(&item.name).exists())
            }
        }
        assert_eq!(fs::read(root.join("a11 x.txt")).unwrap(), b"no tocar");
        let stale = found
            .entries
            .iter()
            .find(|e| e.name == "a11 x.txt")
            .unwrap();
        fs::write(root.join("a11 x.txt"), "otra versión").unwrap();
        assert!(remote.remove(dir, stale).await.is_err());
        assert!(join(dir, "../test").is_err());
        assert!(join(dir, "..").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
