use super::*;
use std::{
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{Storage::FileSystem::*, System::Com::*, UI::Shell::*};
pub type Stamp = (u32, u32, u32, u64, u32, u32);
pub fn stamp(path: &Path) -> Res<Stamp> {
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(err)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
    {
        return Err("Elige un archivo normal sin enlaces.".into());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        info.ftLastWriteTime.dwHighDateTime,
        info.ftLastWriteTime.dwLowDateTime,
    ))
}

pub fn editor_path(_: &tauri::AppHandle, choice: &str, name: &str) -> Res<Option<PathBuf>> {
    let ext = Path::new(name)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if choice == "text" {
        return Ok(Some(system_dir().join("notepad.exe")));
    }
    if !matches!(choice, "choose" | "preview") {
        return Err("Aplicación no admitida.".into());
    }
    // Never hand a downloaded program, script or shell shortcut to ShellExecute.
    if !matches!(
        ext.as_str(),
        "txt"
            | "log"
            | "md"
            | "json"
            | "csv"
            | "xml"
            | "yml"
            | "yaml"
            | "toml"
            | "ini"
            | "conf"
            | "css"
            | "rs"
            | "pdf"
            | "png"
            | "bmp"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "tif"
            | "tiff"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "mp3"
            | "mp4"
            | "wav"
    ) {
        return Err("Para esta extensión usa Editar como texto o descarga el archivo.".into());
    }
    Ok(Some(PathBuf::from(choice)))
}
pub fn launch(path: &Path, editor: Option<&Path>) -> Res<()> {
    if let Some(exe) = editor.filter(|p| p.is_absolute()) {
        let mut child = std::process::Command::new(exe)
            .arg(path)
            .spawn()
            .map_err(err)?;
        thread::spawn(move || {
            let _ = child.wait();
        });
        return Ok(());
    }
    let choose = editor == Some(Path::new("choose"));
    let target = if editor.is_some() {
        path
    } else {
        path.parent().ok_or("Falta la carpeta local.")?
    };
    let file = target
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // A dedicated STA owns the shell dialog. No command interpreter is involved.
    thread::spawn(move || unsafe {
        if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return false;
        }
        let ok = if choose {
            let request = OPENASINFO {
                pcszFile: file.as_ptr(),
                pcszClass: std::ptr::null(),
                oaifInFlags: OAIF_EXEC | OAIF_HIDE_REGISTRATION,
            };
            SHOpenWithDialog(std::ptr::null_mut(), &request) >= 0
        } else {
            ShellExecuteW(
                std::ptr::null_mut(),
                windows_sys::core::w!("open"),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            ) as usize
                > 32
        };
        CoUninitialize();
        ok
    })
    .join()
    .unwrap_or(false)
    .then_some(())
    .ok_or_else(|| "Windows no abrió el archivo. Prueba otra aplicación.".into())
}
