// Only accept the exact stable artifact published by scripts/release.py.
// No URL, checksum, installation path or command comes from the webview.
use crate::{err, Res};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    time::Duration,
};

const LATEST: &str = "https://api.github.com/repos/spcanales/Puerto/releases/latest";
const DOWNLOAD: &str = "https://github.com/spcanales/Puerto/releases/download";
const MAX_JSON: u64 = 2 * 1024 * 1024;
const MAX_PACKAGE: u64 = 256 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub(crate) struct Package {
    pub version: String,
    pub name: String,
    pub size: u64,
    #[serde(skip)]
    url: String,
    #[serde(skip)]
    sha256: String,
}

fn asset_name(version: &str, os: &str, cpu: &str) -> Res<String> {
    Ok(match (os, cpu) {
        ("macos", "aarch64") => format!("Puerto-{version}-macOS-arm64.zip"),
        ("macos", "x86_64") => format!("Puerto-{version}-macOS-x86_64.zip"),
        ("windows", "aarch64") => format!("Puerto-{version}-windows-arm64-setup.exe"),
        ("windows", "x86_64") => format!("Puerto-{version}-windows-x64-setup.exe"),
        ("linux", "aarch64") => format!("puerto_{version}_arm64.deb"),
        ("linux", "x86_64") => format!("puerto_{version}_amd64.deb"),
        _ => return Err("Puerto no tiene un instalador para este equipo.".into()),
    })
}

impl Release {
    fn select(self, current: &str, os: &str, cpu: &str) -> Res<Option<Package>> {
        if self.draft || self.prerelease {
            return Ok(None);
        }
        let version = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name);
        let latest = Version::parse(version).map_err(|_| "La versión de GitHub no es válida.")?;
        if !latest.pre.is_empty()
            || !latest
                .cmp_precedence(&Version::parse(current).map_err(err)?)
                .is_gt()
        {
            return Ok(None);
        }
        if !latest.build.is_empty() {
            return Err("Etiqueta de publicación no compatible.".into());
        }
        let name = asset_name(version, os, cpu)?;
        let mut matches = self.assets.into_iter().filter(|a| a.name == name);
        let asset = matches.next().filter(|a| a.state == "uploaded").ok_or_else(||
            format!("Puerto {version} aún no tiene paquete para este equipo. Vuelve a buscar más tarde."))?;
        let url = format!("{DOWNLOAD}/{}/{name}", self.tag_name);
        if matches.next().is_some()
            || asset.browser_download_url != url
            || !(1..=MAX_PACKAGE).contains(&asset.size)
        {
            return Err("El paquete de GitHub no es válido.".into());
        }
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("GitHub aún no ha publicado el SHA-256 del paquete.")?
            .to_ascii_lowercase();
        Ok(Some(Package {
            version: version.into(),
            name,
            size: asset.size,
            url,
            sha256,
        }))
    }
}

fn get(url: &str, timeout: u64) -> Res<ureq::Response> {
    let client = ureq::AgentBuilder::new()
        .user_agent(concat!("Puerto/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .redirects(0)
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(20))
        .timeout(Duration::from_secs(timeout))
        .build();
    let mut target = url.to_owned();
    for _ in 0..3 {
        let response = client.get(&target).call().map_err(|e| match e {
            ureq::Error::Status(403 | 429, _) => {
                "GitHub limitó las consultas. Vuelve a intentarlo más tarde.".into()
            }
            ureq::Error::Status(code, _) => format!("GitHub respondió con el error {code}."),
            _ => "No se pudo conectar con GitHub. Comprueba tu conexión.".into(),
        })?;
        match response.status() {
            200 => return Ok(response),
            301 | 302 | 303 | 307 | 308 if url != LATEST => {
                target = response
                    .header("Location")
                    .filter(|s| {
                        s.starts_with("https://release-assets.githubusercontent.com/")
                            || s.starts_with("https://objects.githubusercontent.com/")
                    })
                    .ok_or("Redirección de descarga no permitida.")?
                    .into();
            }
            _ => break,
        }
    }
    Err("Respuesta de GitHub inesperada.".into())
}

pub(super) fn latest(current: &str) -> Res<Option<Package>> {
    let mut data = Vec::new();
    get(LATEST, 15)?
        .into_reader()
        .take(MAX_JSON + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    if data.len() as u64 > MAX_JSON {
        return Err("La respuesta de GitHub excede el tamaño permitido.".into());
    }
    let release: Release =
        serde_json::from_slice(&data).map_err(|_| "Respuesta de GitHub no válida.")?;
    release.select(current, std::env::consts::OS, super::architecture()?)
}

impl Package {
    pub fn download(&self, file: &mut std::fs::File, progress: impl Fn(u8)) -> Res<()> {
        let response = get(&self.url, 600)?;
        self.copy_verified(response.into_reader(), &mut *file, progress)?;
        file.sync_all().map_err(err)
    }

    // Also re-read the cached file immediately before handing it to the OS.
    pub fn copy_verified(
        &self,
        mut input: impl Read,
        mut output: impl Write,
        progress: impl Fn(u8),
    ) -> Res<()> {
        let mut hash = Sha256::new();
        let mut buffer = [0; 65536];
        let mut bytes = 0;
        let mut percent = 0;
        loop {
            let n = input.read(&mut buffer).map_err(err)?;
            if n == 0 {
                break;
            }
            bytes += n as u64;
            if bytes > self.size {
                return Err("El paquete supera el tamaño publicado.".into());
            }
            hash.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(err)?;
            let next = (100 * bytes / self.size) as u8;
            if next > percent && next < 100 {
                percent = next;
                progress(next);
            }
        }
        let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if bytes != self.size || actual != self.sha256 {
            return Err(
                "El tamaño o SHA-256 no coincide con GitHub. Vuelve a descargar el paquete.".into(),
            );
        }
        progress(100);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn release(tag: &str) -> Release {
        let version = tag.trim_start_matches('v');
        let names = [
            format!("Puerto-{version}-fuente.zip"),
            format!("Puerto-{version}-macOS-arm64.zip"),
            format!("Puerto-{version}-macOS-x86_64.zip"),
            format!("Puerto-{version}-windows-arm64-setup.exe"),
            format!("Puerto-{version}-windows-x64-setup.exe"),
            format!("puerto_{version}_amd64.deb"),
            format!("puerto_{version}_arm64.deb"),
        ];
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: names
                .into_iter()
                .map(|name| Asset {
                    browser_download_url: format!("{DOWNLOAD}/{tag}/{name}"),
                    name,
                    state: "uploaded".into(),
                    size: 3,
                    digest: Some(
                        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                            .into(),
                    ),
                })
                .collect(),
        }
    }

    #[test]
    fn picks_exact_artifact_for_all_six_targets() {
        for (os, cpu, expected) in [
            ("macos", "aarch64", 1),
            ("macos", "x86_64", 2),
            ("windows", "aarch64", 3),
            ("windows", "x86_64", 4),
            ("linux", "x86_64", 5),
            ("linux", "aarch64", 6),
        ] {
            let r = release("v0.12.0");
            let name = r.assets[expected].name.clone();
            let p = r.select("0.9.0", os, cpu).unwrap().unwrap();
            assert_eq!(p.name, name);
            assert_eq!(p.version, "0.12.0");
        }
        assert!(release("v1.0.0").select("0.9.0", "windows", "x86").is_err());
    }

    fn select(r: Release) -> Res<Option<Package>> {
        r.select("0.12.0", "macos", "aarch64")
    }

    #[test]
    fn only_offers_newer_stable_releases() {
        for tag in [
            "v0.12.0",
            "v0.11.9",
            "0.9.4",
            "v1.0.0-rc.1",
            "v0.12.0+build",
        ] {
            assert!(select(release(tag)).unwrap().is_none());
        }
        for (draft, prerelease) in [(true, false), (false, true)] {
            let mut r = release("v3.0.0");
            r.draft = draft;
            r.prerelease = prerelease;
            assert!(select(r).unwrap().is_none());
        }
        assert!(select(release("1.0.0")).unwrap().is_some());
        assert!(select(release("v1.0.0/../../evil")).is_err());
        assert!(release("v1.0.0")
            .select("1.0.0-rc.1", "linux", "aarch64")
            .unwrap()
            .is_some());
    }

    #[test]
    fn no_fallback_to_source_or_incomplete_or_untrusted_packages() {
        for change in 0..8 {
            let mut r = release("v1.0.0");
            let asset = &mut r.assets[1];
            match change {
                0 => {
                    r.assets.remove(1);
                }
                1 => asset.state = "starter".into(),
                2 => asset.digest = None,
                3 => asset.digest = Some("sha256:oops".into()),
                4 => asset.size = MAX_PACKAGE + 1,
                5 => asset.browser_download_url = "https://github.com/other/Puerto/evil.zip".into(),
                6 => asset.size = 0,
                _ => {
                    r.assets.push(release("v1.0.0").assets.remove(1));
                }
            }
            assert!(select(r).is_err());
        }
    }

    #[test]
    fn verifies_size_and_hash_before_completion() {
        let p = select(release("v1.0.0")).unwrap().unwrap();
        for data in ["ab", "abx", "abcd", "abc"] {
            let last = Cell::new(0);
            let ok = p
                .copy_verified(data.as_bytes(), std::io::sink(), |n| last.set(n))
                .is_ok();
            assert_eq!(ok, data == "abc");
            assert_eq!(ok, last.get() == 100);
        }
    }
}
