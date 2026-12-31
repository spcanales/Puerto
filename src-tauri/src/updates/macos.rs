use super::architecture;
use crate::{err, local, Res};
use std::{
    ffi::CString,
    fs::{self, File},
    io::Read,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
};
use uuid::Uuid;

fn bundle(exe: &Path) -> Res<&Path> {
    exe.ancestors()
        .nth(3)
        .filter(|app| {
            app.extension().is_some_and(|v| v == "app") && app.join("Contents/MacOS/puerto") == exe
        })
        .ok_or_else(|| "Instala Puerto.app en Aplicaciones para poder actualizarlo.".into())
}

fn check_info(app: &Path, version: &str) -> Res<()> {
    let info = app.join("Contents/Info.plist");
    let exe = app.join("Contents/MacOS/puerto");
    for path in [
        app,
        &app.join("Contents"),
        &app.join("Contents/MacOS"),
        &info,
        &exe,
    ] {
        if path.symlink_metadata().map_err(err)?.is_symlink() {
            return Err("La aplicación contiene enlaces no permitidos.".into());
        }
    }
    for (key, value) in [
        ("CFBundleIdentifier", "cl.puerto.terminal"),
        ("CFBundleExecutable", "puerto"),
        ("CFBundleShortVersionString", version),
    ] {
        let result = Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw"])
            .arg(&info)
            .output()
            .map_err(err)?;
        if !result.status.success() || String::from_utf8_lossy(&result.stdout).trim() != value {
            return Err("La aplicación no corresponde a la versión de Puerto solicitada.".into());
        }
    }
    Ok(())
}

fn validate(app: &Path, version: &str, cpu: &str) -> Res<()> {
    check_info(app, version)?;
    let exe = app.join("Contents/MacOS/puerto");
    // Native thin Mach-O binaries, as produced by macos-ci.sh. No Xcode required.
    let mut header = [0; 8];
    File::open(exe)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(err)?;
    let expected = if cpu == "aarch64" { 12 } else { 7 };
    if header != [0xcf, 0xfa, 0xed, 0xfe, expected, 0, 0, 1] {
        return Err("El ejecutable no corresponde a la arquitectura de este Mac.".into());
    }
    if !Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .status()
        .map_err(err)?
        .success()
    {
        return Err("macOS no pudo verificar la firma del paquete.".into());
    }
    Ok(())
}

fn swap(a: &Path, b: &Path) -> Res<()> {
    let a = CString::new(a.as_os_str().as_bytes()).map_err(err)?;
    let b = CString::new(b.as_os_str().as_bytes()).map_err(err)?;
    // Both paths live on the same volume. There is never a half-installed app.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(format!(
            "No se pudo reemplazar Puerto.app. {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn replace(
    current: &Path,
    archive: &Path,
    version: &str,
    launch: impl FnOnce(&Path) -> bool,
) -> Res<()> {
    let parent = current.parent().ok_or("Ruta de la aplicación no válida.")?;
    let staging = parent.join(format!(".puerto-{}", Uuid::new_v4()));
    local::directory().create(&staging)
        .map_err(|_| "Sin permiso para actualizar esta copia. Mueve Puerto a Aplicaciones o instala el ZIP manualmente.")?;
    let next = staging.join("Puerto.app");
    let mut cleanup = true;
    let result = (|| {
        if !Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive)
            .arg(&staging)
            .status()
            .map_err(err)?
            .success()
        {
            return Err("No se pudo extraer Puerto.app.".into());
        }
        validate(&next, version, architecture()?)?;
        swap(current, &next)?;
        if !launch(current) {
            if swap(current, &next).is_err() {
                cleanup = false;
                return Err(format!(
                    "No se pudo abrir Puerto. La versión anterior está en {}",
                    next.display()
                ));
            }
            return Err(
                "No se pudo abrir la actualización. Se restauró la versión anterior.".into(),
            );
        }
        Ok(())
    })();
    if cleanup {
        let _ = fs::remove_dir_all(staging);
    }
    result
}

pub(super) fn install(archive: &Path, version: &str) -> Res<()> {
    let exe = std::env::current_exe().map_err(err)?;
    let current = bundle(&exe)?;
    // Another instance may already have replaced this bundle.
    check_info(current, env!("CARGO_PKG_VERSION"))?;
    replace(current, archive, version, |app| {
        Command::new("/usr/bin/open")
            .arg("-n")
            .arg(app)
            .status()
            .is_ok_and(|s| s.success())
    })
}

#[cfg(test)]
pub(super) fn test_replacement(root: &Path, archive: &Path, version: &str) {
    let current = root.join("Puerto.app");
    fs::create_dir(&current).unwrap();
    let marker = current.join("original");
    fs::write(&marker, b"original").unwrap();
    assert!(replace(&current, archive, "0.0.0", |_| panic!(
        "wrong version launched"
    ))
    .is_err());
    assert!(marker.exists());
    assert!(replace(&current, archive, version, |_| false).is_err());
    assert!(marker.exists());
    replace(&current, archive, version, |app| {
        app.join("Contents/MacOS/puerto").is_file()
    })
    .unwrap();
    assert!(!marker.exists());
    validate(&current, version, architecture().unwrap()).unwrap();
    fs::remove_dir_all(current).unwrap();
}

#[test]
fn only_replace_a_running_app_bundle() {
    assert!(bundle(Path::new("/tmp/target/release/puerto")).is_err());
    assert_eq!(
        bundle(Path::new("/Applications/Puerto.app/Contents/MacOS/puerto")).unwrap(),
        Path::new("/Applications/Puerto.app")
    );
}
