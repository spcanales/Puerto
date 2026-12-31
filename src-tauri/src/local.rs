use super::*;
use tokio::fs::OpenOptions;

pub fn directory() -> fs::DirBuilder {
    #[cfg(windows)]
    {
        fs::DirBuilder::new()
    }
    #[cfg(unix)]
    {
        let mut dir = fs::DirBuilder::new();
        dir.mode(0o700);
        dir
    }
}

pub fn create_options() -> OpenOptions {
    let mut file = OpenOptions::new();
    file.create_new(true).write(true);
    #[cfg(unix)]
    file.mode(0o600);
    file
}

pub fn read_options() -> OpenOptions {
    let mut file = OpenOptions::new();
    file.read(true);
    #[cfg(unix)]
    file.custom_flags(libc::O_NOFOLLOW);
    #[cfg(windows)]
    file.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    file
}

#[cfg(unix)]
pub fn reparse(m: &fs::Metadata) -> bool {
    m.is_symlink()
}
#[cfg(unix)]
pub fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.ino() == b.ino() && a.dev() == b.dev()
}
#[cfg(windows)]
pub fn reparse(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0
}
#[cfg(windows)]
pub fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    !reparse(a)
        && !reparse(b)
        && a.creation_time() == b.creation_time()
        && a.file_attributes() == b.file_attributes()
}

pub fn valid_name(name: &str) -> Res<()> {
    remote::leaf(name)?;
    if cfg!(windows) && !windows_name(name) {
        return Err(format!("Nombre no válido en Windows: {name}"));
    }
    Ok(())
}
// Reject device aliases, alternate streams, paths and trimmed names before joining.
fn windows_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        base.as_str(),
        "AUX" | "CON" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    });
    !device
        && !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
        && !name.chars().any(char::is_control)
}

#[cfg(windows)]
pub fn move_new(tmp: &std::path::Path, dest: &std::path::Path) -> Res<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &std::path::Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let (src, dst) = (wide(tmp), wide(dest));
    // MoveFileW fails if another file or folder appeared during the transfer.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(src.as_ptr(), dst.as_ptr()) }
        == 0
    {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_filenames() {
        for n in [
            "..",
            "a:b",
            "C:\\folder",
            "a/b",
            "file.",
            "CON.txt",
            "NUL",
            "com1.log",
            "LPT²",
            "abc ",
        ] {
            assert!(!windows_name(n), "{n}")
        }
        for n in ["ejemplo ç.pdf", ".oculto", "com11", "conexión"] {
            assert!(windows_name(n))
        }
    }

    #[cfg(windows)]
    #[test]
    fn no_replace() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        fs::write(&a, b"original").unwrap();
        fs::write(&b, b"anterior").unwrap();
        assert!(move_new(&a, &b).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"anterior");
        move_new(&a, &dir.join("nuevo")).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
