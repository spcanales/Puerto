use super::*;
use credentials::{account, SERVICE};
use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
use zeroize::{Zeroize, Zeroizing};

fn target(p: &Profile) -> Vec<u16> {
    format!("{SERVICE}/{}", account(p))
        .encode_utf16()
        .chain(Some(0))
        .collect()
}
fn failure() -> Res<()> {
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
        Ok(())
    } else {
        Err(format!("Administrador de credenciales de Windows: {e}"))
    }
}
pub fn save(p: &Profile, value: &[u8]) -> Res<()> {
    let mut target = target(p);
    let mut user: Vec<u16> = p.user.encode_utf16().chain(Some(0)).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        CredentialBlobSize: value.len() as u32,
        CredentialBlob: value.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // CredWriteW copies the UTF-8 blob synchronously into the current user's vault.
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}
pub fn read(p: &Profile) -> Res<Option<Zeroizing<Vec<u8>>>> {
    let mut ptr = std::ptr::null_mut();
    if unsafe { CredReadW(target(p).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } == 0 {
        return failure().map(|_| None);
    }
    // Both pointers belong to the one allocation returned by CredReadW.
    unsafe {
        let cred = &*ptr;
        let value = if !cred.CredentialBlob.is_null() && cred.CredentialBlobSize > 0 {
            let bytes = std::slice::from_raw_parts_mut(
                cred.CredentialBlob,
                cred.CredentialBlobSize as usize,
            );
            let copy = Zeroizing::new(bytes.to_vec());
            bytes.zeroize();
            Some(copy)
        } else {
            None
        };
        CredFree(ptr.cast());
        Ok(value)
    }
}
pub fn forget(p: &Profile) -> Res<()> {
    if unsafe { CredDeleteW(target(p).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return failure();
    }
    Ok(())
}
