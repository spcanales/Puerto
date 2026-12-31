#[cfg(target_os = "macos")]
mod macos;
mod release;

use crate::{editing::Edits, err, local, Res, Sessions};
use release::Package;
use serde::Serialize;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};
use tauri::{ipc::Channel, AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use uuid::Uuid;

fn architecture() -> Res<&'static str> {
    // An Intel build can be running under Rosetta or Windows emulation.
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    if Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.optional.arm64"])
        .output()
        .is_ok_and(|r| r.status.success() && r.stdout == b"1\n")
    {
        return Ok("aarch64");
    }
    #[cfg(windows)]
    if ["PROCESSOR_ARCHITEW6432", "PROCESSOR_ARCHITECTURE"]
        .iter()
        .any(|key| std::env::var(key).is_ok_and(|s| s.eq_ignore_ascii_case("ARM64")))
    {
        return Ok("aarch64");
    }
    #[cfg(target_os = "linux")]
    if let Ok(info) = Command::new("/usr/bin/dpkg")
        .arg("--print-architecture")
        .output()
    {
        return match info.stdout.as_slice() {
            b"amd64\n" => Ok("x86_64"),
            b"arm64\n" => Ok("aarch64"),
            _ => Err("Esta arquitectura de Debian no es compatible.".into()),
        };
    }
    Ok(std::env::consts::ARCH)
}

// Each download lives in a new private directory. Keep the path in Rust only.
struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

fn clean_cache(root: &Path) {
    // Windows may still have the NSIS installer open when Puerto exits.
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err() {
            continue;
        }
        if let Ok(meta) = entry.path().symlink_metadata() {
            if meta.is_dir()
                && !local::reparse(&meta)
                && meta
                    .modified()
                    .and_then(|t| t.elapsed().map_err(std::io::Error::other))
                    .is_ok_and(|age| age > Duration::from_secs(86400))
            {
                // Never recursively delete files the user may have put here.
                if let Ok(files) = fs::read_dir(entry.path()) {
                    for file in files.flatten() {
                        let name = file.file_name();
                        let name = name.to_string_lossy();
                        if (name.starts_with("Puerto-")
                            && (name.ends_with(".zip") || name.ends_with("-setup.exe")))
                            || (name.starts_with("puerto_") && name.ends_with(".deb"))
                        {
                            let _ = fs::remove_file(file.path());
                        }
                    }
                    let _ = fs::remove_dir(entry.path());
                }
            }
        }
    }
}

impl Staged {
    fn download(root: &Path, package: &Package, progress: impl Fn(u8)) -> Res<Self> {
        local::directory()
            .recursive(true)
            .create(root)
            .map_err(err)?;
        let dir = root.join(Uuid::new_v4().to_string());
        local::directory().create(&dir).map_err(err)?;
        let staged = Self(dir.join(&package.name));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .open(&staged.0)
            .map_err(err)?;
        package.download(&mut file, progress)?;
        Ok(staged)
    }

    fn verify(&self, package: &Package) -> Res<()> {
        let meta = self.0.symlink_metadata().map_err(err)?;
        if !meta.is_file() || local::reparse(&meta) {
            return Err("El instalador local no es válido.".into());
        }
        let file = File::open(&self.0).map_err(err)?;
        package.copy_verified(file, std::io::sink(), |_| {})
    }
}

struct Candidate {
    package: Package,
    staged: Option<Staged>,
}
impl Candidate {
    fn verified_path(&self) -> Res<&Path> {
        let file = self
            .staged
            .as_ref()
            .ok_or("Descarga primero la actualización.")?;
        file.verify(&self.package)?;
        Ok(&file.0)
    }
}

#[derive(Default)]
pub struct Updates(Mutex<Option<Candidate>>);

// Serialize operations without holding a lock on the UI thread.
async fn run<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle, &mut Option<Candidate>) -> Res<T> + Send + 'static,
) -> Res<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Updates>();
        let mut selected = state
            .0
            .try_lock()
            .map_err(|_| "Ya hay una actualización en curso.")?;
        work(&app, &mut selected)
    })
    .await
    .map_err(err)?
}

fn cache(app: &AppHandle) -> Res<PathBuf> {
    Ok(app
        .path()
        .app_cache_dir()
        .map_err(err)?
        .join("Actualizaciones"))
}

#[derive(Serialize)]
pub struct Offer {
    #[serde(flatten)]
    package: Package,
    ready: bool,
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> Res<Option<Offer>> {
    run(app, |app, selected| {
        if selected.is_none() {
            clean_cache(&cache(app)?);
        }
        let Some(package) = release::latest(env!("CARGO_PKG_VERSION"))? else {
            *selected = None;
            return Ok(None);
        };
        // A manual recheck can reuse the download only if GitHub still lists
        // exactly the same release asset and the local file still matches it.
        let ready = selected
            .as_ref()
            .is_some_and(|c| c.package == package && c.verified_path().is_ok());
        if !ready {
            *selected = Some(Candidate {
                package: package.clone(),
                staged: None,
            });
        }
        Ok(Some(Offer { package, ready }))
    })
    .await
}

#[tauri::command]
pub async fn download_update(app: AppHandle, progress: Channel<u8>) -> Res<()> {
    run(app, move |app, selected| {
        let candidate = selected
            .as_mut()
            .ok_or("Primero busca una actualización.")?;
        candidate.staged = Some(Staged::download(&cache(app)?, &candidate.package, |p| {
            let _ = progress.send(p);
        })?);
        Ok(())
    })
    .await
}

fn ensure_idle(app: &AppHandle) -> Res<()> {
    let sessions = app.state::<Sessions>();
    let transferring = sessions
        .0
        .lock()
        .map_err(err)?
        .values()
        .filter_map(|s| s.browser.as_ref())
        .any(|b| b.transfers.busy());
    if transferring || app.state::<Edits>().busy() {
        return Err("Finaliza las transferencias y ediciones SFTP antes de instalar.".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Res<bool> {
    run(app, |app, selected| {
        let candidate = selected.as_ref().ok_or("Primero busca una actualización.")?;
        ensure_idle(app)?;
        let action = if cfg!(windows) {
            "Abrir instalador"
        } else {
            "Instalar y reiniciar"
        };
        let ok = app.dialog()
            .message("Se cerrarán todas las terminales y conexiones SSH. Guarda tu trabajo antes de continuar.")
            .title(format!("Actualizar a Puerto {}", candidate.package.version))
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(action.into(), "Cancelar".into()))
            .blocking_show();
        if !ok {
            return Ok(false);
        }
        ensure_idle(app)?;
        let path = candidate.verified_path()?;
        #[cfg(target_os = "macos")]
        macos::install(path, &candidate.package.version)?;
        #[cfg(windows)]
        Command::new(path)
            .current_dir(path.parent().unwrap())
            .spawn()
            .map_err(err)?;
        #[cfg(target_os = "linux")]
        install_deb(path, &candidate.package.version)?;
        #[cfg(not(windows))]
        drop(selected.take());
        // ExitRequested uses Puerto's normal session and child process cleanup.
        #[cfg(target_os = "linux")]
        app.request_restart();
        #[cfg(not(target_os = "linux"))]
        app.exit(0);
        Ok(true)
    }).await
}

#[tauri::command]
pub async fn show_update(app: AppHandle) -> Res<()> {
    run(app, |_, selected| {
        let path = selected
            .as_ref()
            .ok_or("No hay descarga.")?
            .verified_path()?;
        #[cfg(target_os = "macos")]
        let child = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
        #[cfg(target_os = "linux")]
        let child = Command::new("/usr/bin/gio")
            .arg("open")
            .arg(path.parent().unwrap())
            .spawn();
        #[cfg(windows)]
        let child = Command::new(
            crate::lifecycle::system_dir()
                .parent()
                .unwrap()
                .join("explorer.exe"),
        )
        .arg(path.parent().unwrap())
        .spawn();
        let mut child = child.map_err(err)?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    })
    .await
}

#[cfg(target_os = "linux")]
fn install_deb(path: &Path, version: &str) -> Res<()> {
    let arch = if architecture()? == "aarch64" {
        "arm64"
    } else {
        "amd64"
    };
    for (field, expected) in [
        ("Package", "puerto"),
        ("Version", version),
        ("Architecture", arch),
    ] {
        let result = Command::new("/usr/bin/dpkg-deb")
            .arg("-f")
            .arg(path)
            .arg(field)
            .output()
            .map_err(err)?;
        if !result.status.success() || String::from_utf8_lossy(&result.stdout).trim() != expected {
            return Err("El paquete Debian no corresponde a esta actualización.".into());
        }
    }
    let status = Command::new("/usr/bin/pkexec")
        .args([
            "--disable-internal-agent",
            "/usr/bin/apt-get",
            "--no-remove",
            "--no-install-recommends",
            "-y",
            "install",
        ])
        .arg(path)
        .status()
        .map_err(|_| {
            "No se pudo abrir la autorización de Debian. Puedes instalar el .deb manualmente."
        })?;
    match status.code() {
        Some(0) => Ok(()),
        Some(126) => Err("Instalación cancelada.".into()),
        _ => Err("Debian no pudo instalar la actualización. Comprueba los permisos o instala el .deb manualmente.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "consulta y descarga el paquete oficial de GitHub sin instalarlo"]
    fn github_download() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let package = release::latest("0.0.0").unwrap().unwrap();
        println!("{} ({} bytes)", package.name, package.size);
        let staged = Staged::download(&root, &package, |_| {}).unwrap();
        staged.verify(&package).unwrap();
        #[cfg(target_os = "macos")]
        macos::test_replacement(&root, &staged.0, &package.version);
        fs::write(&staged.0, b"corrupt").unwrap();
        assert!(staged.verify(&package).is_err());
        drop(staged);
        fs::remove_dir(root).unwrap();
    }
}
