use super::*;
use rusqlite::OptionalExtension;
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use zeroize::Zeroizing;

pub(crate) const SERVICE: &str = "cl.puerto.terminal.ssh";
#[cfg(target_os = "macos")]
const NOT_FOUND: i32 = -25300;
pub(crate) fn account(p: &Profile) -> String {
    format!(
        "{}@{}:{} ({})",
        p.user,
        p.host,
        p.port.map(|v| v.to_string()).unwrap_or_default(),
        p.id
    )
}
fn check(secret: &str) -> Res<()> {
    if secret.is_empty() || secret.len() > 1023 || secret.contains(['\0', '\n', '\r']) {
        return Err("Usa una contraseña de 1 a 1023 bytes, sin saltos de línea.".into());
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn read(p: &Profile) -> Res<Option<Zeroizing<Vec<u8>>>> {
    match get_generic_password(SERVICE, &account(p)) {
        Ok(value) => Ok(Some(Zeroizing::new(value))),
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(e) => Err(format!("No se pudo acceder al Llavero de macOS. {e}")),
    }
}
#[cfg(target_os = "macos")]
fn forget(p: &Profile) -> Res<()> {
    match delete_generic_password(SERVICE, &account(p)) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == NOT_FOUND => Ok(()),
        Err(e) => Err(format!("No se pudo quitar la contraseña del Llavero. {e}")),
    }
}
#[cfg(target_os = "macos")]
fn save(item: &Profile, value: &[u8]) -> Res<()> {
    set_generic_password(SERVICE, &account(item), value)
        .map_err(|e| format!("No se pudo guardar en el Llavero. {e}"))
}

#[cfg(target_os = "linux")]
mod desktop {
    use super::*;
    use std::process::{Command, Stdio};

    // Only the service and account are attributes. Never pass the secret in
    // arguments, the environment, the database, or diagnostic messages.
    fn tool(p: &Profile, op: &str, secret: Option<&[u8]>) -> Res<Option<Zeroizing<Vec<u8>>>> {
        let mut cmd = Command::new("/usr/bin/secret-tool");
        cmd.arg(op);
        if secret.is_some() {
            cmd.arg("--label=Puerto SSH");
        }
        let mut child = cmd
            .args(["service", SERVICE, "account", &account(p)])
            .stdin(if secret.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?;
        let write = secret
            .map(|s| child.stdin.take().unwrap().write_all(s))
            .transpose();
        let output = child.wait_with_output().map_err(err)?;
        let value = Zeroizing::new(output.stdout);
        write.map_err(err)?;
        if !output.status.success() {
            if secret.is_none() && output.status.code() == Some(1) && output.stderr.is_empty() {
                return Ok(None);
            }
            return Err("No se pudo acceder al llavero. Desbloquea el servicio de secretos de tu escritorio o usa la contraseña una sola vez.".into());
        }
        Ok((op == "lookup" && !value.is_empty()).then_some(value))
    }
    pub(super) fn read(p: &Profile) -> Res<Option<Zeroizing<Vec<u8>>>> {
        tool(p, "lookup", None)
    }
    pub(super) fn forget(p: &Profile) -> Res<()> {
        tool(p, "clear", None).map(drop)
    }
    pub(super) fn save(p: &Profile, v: &[u8]) -> Res<()> {
        tool(p, "store", Some(v)).map(drop)
    }
}
#[cfg(windows)]
use crate::lifecycle::vault::{forget, read, save};
#[cfg(target_os = "linux")]
use desktop::{forget, read, save};
fn lookup(con: &Connection, id: &str) -> Res<Option<Profile>> {
    let row: Option<String> = con
        .query_row("SELECT body FROM profiles WHERE id=?", [id], |row| {
            row.get(0)
        })
        .optional()
        .map_err(err)?;
    row.map(|s| serde_json::from_str(&s).map_err(err))
        .transpose()
}
pub fn for_session(
    con: &Connection,
    p: &Profile,
    once: Option<String>,
) -> Res<Option<Zeroizing<Vec<u8>>>> {
    if let Some(value) = once {
        let secret = Zeroizing::new(value);
        check(&secret)?;
        return Ok(Some(Zeroizing::new(secret.as_bytes().to_vec())));
    }
    if let Some(old) = lookup(con, &p.id)? {
        if old.saved && account(&old) == account(p) {
            return read(&old);
        }
    }
    Ok(None)
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Keep,
    Save,
    Forget,
}

fn edit(
    con: &mut Connection,
    mut item: Profile,
    action: Action,
    password: Option<String>,
) -> Res<Profile> {
    let secret = password.map(Zeroizing::new);
    item.validate()?;
    let tx = con.transaction().map_err(err)?;
    let old = if item.id.is_empty() {
        item.id = Uuid::new_v4().to_string();
        None
    } else {
        Some(lookup(&tx, &item.id)?.ok_or("Esta conexión ya no existe.")?)
    };
    let previous = old.as_ref().filter(|v| v.saved);
    let changed = previous.is_some_and(|v| account(v) != account(&item));
    if changed && matches!(action, Action::Keep) {
        return Err("Ingresa la contraseña para el nuevo destino o quita la anterior.".into());
    }
    item.saved = match action {
        Action::Keep => previous.is_some(),
        Action::Save => true,
        Action::Forget => false,
    };
    if item.name.trim().is_empty() {
        item.name = item.host.clone()
    }
    tx.execute(
        "INSERT OR REPLACE INTO profiles VALUES (?1,?2,?3)",
        params![
            item.id,
            item.name,
            serde_json::to_string(&item).map_err(err)?
        ],
    )
    .map_err(err)?;
    if matches!(action, Action::Save) {
        let value = secret.as_deref().ok_or("Falta la contraseña.")?;
        check(value)?;
        save(&item, value.as_bytes())?;
    }
    if let Some(p) = previous.filter(|_| changed || !item.saved) {
        if let Err(e) = forget(p) {
            if item.saved {
                let _ = forget(&item);
            }
            return Err(e);
        }
    }
    if let Err(e) = tx.commit() {
        if item.saved && (changed || previous.is_none()) {
            let _ = forget(&item);
        }
        return Err(err(e));
    }
    Ok(item)
}
#[tauri::command]
pub async fn save_host(
    db: State<'_, Db>,
    item: Profile,
    action: Action,
    password: Option<String>,
) -> Res<Profile> {
    let mut con = db.0.lock().map_err(err)?;
    edit(&mut con, item, action, password)
}
fn delete(con: &mut Connection, id: &str) -> Res<()> {
    let tx = con.transaction().map_err(err)?;
    let old = lookup(&tx, id)?;
    tx.execute("DELETE FROM profiles WHERE id=?", [id])
        .map_err(err)?;
    if let Some(p) = old.filter(|p| p.saved) {
        forget(&p)?
    }
    tx.commit().map_err(err)
}
#[tauri::command]
pub async fn remove(db: State<'_, Db>, id: String) -> Res<()> {
    let mut con = db.0.lock().map_err(err)?;
    delete(&mut con, &id)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_once() {
        let mut db = Connection::open_in_memory().unwrap();
        init_db(&db).unwrap();
        let p: Profile = serde_json::from_str(r#"{"host":"test.invalid"}"#).unwrap();
        let p = edit(&mut db, p, Action::Keep, None).unwrap();
        assert!(!p.saved);
        let once = for_session(&db, &p, Some("  prueba  ".into()))
            .unwrap()
            .unwrap();
        assert_eq!(once.as_slice(), b"  prueba  ");
        assert!(for_session(&db, &p, None).unwrap().is_none());
        assert!(check("x\ny").is_err())
    }
    #[test]
    #[ignore = "Utiliza un registro temporal del llavero del sistema"]
    fn keychain_round_trip() {
        let mut db = Connection::open_in_memory().unwrap();
        init_db(&db).unwrap();
        let value = Uuid::new_v4().to_string();
        let original = Profile {
            host: "test.invalid".into(),
            user: "puerto-test".into(),
            ..Profile::default()
        };
        let p = edit(&mut db, original, Action::Save, Some(value.clone())).unwrap();
        struct Cleanup(Profile);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = forget(&self.0);
            }
        }
        let _guard = Cleanup(p.clone());
        let stored: String = db
            .query_row("SELECT body FROM profiles", [], |r| r.get(0))
            .unwrap();
        assert!(!stored.contains(&value));
        let loaded: Profile = serde_json::from_str(&stored).unwrap();
        assert!(loaded.saved);
        for _ in 0..2 {
            assert_eq!(
                for_session(&db, &loaded, None).unwrap().unwrap().as_slice(),
                value.as_bytes()
            )
        }
        let mut changed = p.clone();
        changed.user = "other".into();
        assert!(for_session(&db, &changed, None).unwrap().is_none());
        assert!(edit(&mut db, changed, Action::Keep, None).is_err());
        let p = edit(&mut db, p, Action::Keep, None).unwrap();
        let p = edit(&mut db, p, Action::Save, Some("nueva prueba".into())).unwrap();
        assert_eq!(read(&p).unwrap().unwrap().as_slice(), b"nueva prueba");
        let p = edit(&mut db, p, Action::Forget, None).unwrap();
        assert!(read(&p).unwrap().is_none());
        let p = edit(&mut db, p, Action::Save, Some(value)).unwrap();
        delete(&mut db, &p.id).unwrap();
        assert!(read(&p).unwrap().is_none())
    }
}
