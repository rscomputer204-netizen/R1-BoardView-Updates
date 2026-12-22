//! Stable Windows update channel. Only a pinned publisher, the fixed public repository,
//! and the exact release payload below are trusted. Viewer requests are anonymous.
use crate::library::{catalog::sha256_hex, public_http::agent};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::Security::Cryptography::*;

pub const REPO: &str = "rscomputer204-netizen/R1-BoardView-Updates";
pub const CHANNEL: &str = "main";
pub const APP: &str = "R1 BoardView";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const EXE: &str = "BoardViewer.exe";
pub const META: &str = "update-manifest.json";
pub const SIG: &str = "update-manifest.sig";
pub const PAYLOAD: &[&str] = &[
    EXE,
    "THIRD_PARTY_NOTICES.md",
    "licenses/pdfcraft/LICENSE-APACHE",
    "licenses/pdfcraft/LICENSE-MIT",
    "ReleaseNotes.txt",
];
pub const PUBLIC_KEY: &[u8] = include_bytes!("../assets/update-publisher.pub");
pub type Result<T> = std::result::Result<T, String>;
pub fn version(s: &str) -> Result<[u16; 3]> {
    let parts: Vec<_> = s.split('.').collect();
    if parts.len() != 3 {
        return Err("Expected version X.Y.Z".into());
    }
    let mut out = [0; 3];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p.parse().map_err(|_| "Invalid version")?;
        if out[i].to_string() != *p {
            return Err("Noncanonical version".into());
        }
    }
    Ok(out)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileInfo {
    pub sha256: String,
    pub bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u8,
    pub software_name: String,
    pub target: String,
    pub current_version: String,
    pub latest_version: String,
    pub release_date: String,
    pub changelog: String,
    pub updated_files: Vec<String>,
    pub deleted_files: Vec<String>,
    pub files: BTreeMap<String, FileInfo>,
}
pub fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
impl Manifest {
    pub fn validate(&self) -> Result<()> {
        if self.schema != 1
            || self.software_name != APP
            || self.target != "windows-x86_64"
            || version(&self.latest_version)? <= version(&self.current_version)?
            || self.changelog.trim().is_empty()
            || self.changelog.len() > 8192
            || self.release_date.len() != 20
        {
            return Err("Invalid release metadata".into());
        }
        if !PAYLOAD[..4].iter().all(|p| self.files.contains_key(*p)) {
            return Err("Incomplete release".into());
        }
        for (p, f) in &self.files {
            if !PAYLOAD.contains(&p.as_str())
                || !valid_hex(&f.sha256, 64)
                || f.bytes == 0
                || f.bytes > size_limit(p)
            {
                return Err(format!("Invalid release file: {p}"));
            }
        }
        if self
            .updated_files
            .iter()
            .any(|p| !self.files.contains_key(p))
            || self
                .deleted_files
                .iter()
                .any(|p| !PAYLOAD.contains(&p.as_str()) || self.files.contains_key(p))
        {
            return Err("Invalid change list".into());
        }
        Ok(())
    }
}
pub fn size_limit(p: &str) -> u64 {
    if p == EXE { 64 << 20 } else { 1 << 20 }
}
pub fn verify_signed(raw: &[u8], sig: &[u8]) -> Result<Manifest> {
    let sig = STANDARD
        .decode(sig)
        .map_err(|_| "Invalid signature encoding")?;
    if raw.len() > 65536 || sig.len() != 64 {
        return Err("Invalid signed release".into());
    }
    let hash = Sha256::digest(raw);
    let mut key = std::ptr::null_mut();
    // CNG validates the standard P-256 ECDSA signature. The private key never ships.
    unsafe {
        if BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            std::ptr::null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            PUBLIC_KEY.as_ptr(),
            PUBLIC_KEY.len() as u32,
            0,
        ) != 0
        {
            return Err("Invalid publisher public key".into());
        }
        let status = BCryptVerifySignature(
            key,
            std::ptr::null(),
            hash.as_ptr(),
            32,
            sig.as_ptr(),
            64,
            0,
        );
        BCryptDestroyKey(key);
        if status != 0 {
            return Err("Publisher signature verification failed".into());
        }
    }
    let m: Manifest = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    m.validate()?;
    Ok(m)
}
#[derive(Clone)]
pub struct Release {
    pub manifest: Manifest,
    commit: String,
    raw: Vec<u8>,
    signature: Vec<u8>,
}
fn response(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let r = agent()
        .get(url)
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(format!(
            "GitHub HTTP {}. Check the network or try again later.",
            r.status()
        ));
    }
    Ok(r)
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>> {
    response(url)?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InstallProgress {
    #[default]
    Preparing,
    Downloading {
        received: u64,
        total: u64,
    },
    Verifying,
    Installing,
}

impl InstallProgress {
    /// 100% is reserved for successful activation, not the last network packet.
    pub fn percent(self) -> u8 {
        match self {
            Self::Preparing | Self::Downloading { total: 0, .. } => 0,
            Self::Downloading { received, total } => {
                ((100u128 * received as u128 / total as u128).min(99)) as u8
            }
            Self::Verifying | Self::Installing => 99,
        }
    }
}

fn copy_download(
    mut reader: impl Read,
    mut out: impl Write,
    size: u64,
    report: &mut dyn FnMut(u64),
) -> Result<()> {
    let mut received = 0u64;
    let mut buf = [0u8; 65536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > size {
            return Err("Download exceeds signed size".into());
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        report(received);
    }
    if received != size {
        return Err("Incomplete download".into());
    }
    Ok(())
}
fn raw_url(commit: &str, name: &str) -> String {
    format!("https://raw.githubusercontent.com/{REPO}/{commit}/{name}")
}
pub fn check() -> Result<Release> {
    let ref_url = format!("https://api.github.com/repos/{REPO}/git/ref/heads/{CHANNEL}");
    let r: serde_json::Value =
        serde_json::from_slice(&get(&ref_url, 16384)?).map_err(|e| e.to_string())?;
    let commit = r["object"]["sha"]
        .as_str()
        .filter(|s| valid_hex(s, 40))
        .ok_or("Invalid GitHub commit")?
        .to_owned();
    let raw = get(&raw_url(&commit, META), 65536)?;
    let signature = get(&raw_url(&commit, SIG), 128)?;
    let manifest = verify_signed(&raw, &signature)?;
    Ok(Release {
        manifest,
        commit,
        raw,
        signature,
    })
}
fn cache() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("R1 IT LAB/BoardViewer/Updates-v1"))
        .ok_or("LOCALAPPDATA unavailable".into())
}
fn verified(path: &Path, info: &FileInfo) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() != info.bytes {
        return Err("File type or size mismatch".into());
    }
    let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let digest: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if digest != info.sha256 {
        return Err(format!("SHA-256 mismatch: {}", path.display()));
    }
    Ok(())
}
fn verify_dir(dir: &Path, id: &str) -> Result<Manifest> {
    if !valid_hex(id, 64) {
        return Err("Invalid release ID".into());
    }
    let raw = bounded_read(&dir.join(META), 65536)?;
    if sha256_hex(&raw) != id {
        return Err("Manifest digest mismatch".into());
    }
    let m = verify_signed(&raw, &bounded_read(&dir.join(SIG), 128)?)?;
    for (name, info) in &m.files {
        verified(&dir.join(name), info)?;
    }
    Ok(m)
}
pub fn bounded_read(p: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(p)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("File exceeds release size limit".into());
    }
    Ok(bytes)
}
#[derive(Default, Serialize, Deserialize)]
struct Active {
    current: String,
    previous: Option<String>,
}
fn active(root: &Path) -> Option<Active> {
    serde_json::from_slice(&bounded_read(&root.join("active.json"), 4096).ok()?).ok()
}
fn activate(root: &Path, state: &Active) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, state).map_err(|e| e.to_string())?;
    file.flush()
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(root.join("active.json"))
        .map_err(|e| e.to_string())?;
    Ok(())
}
/// Stage in a fresh same-volume directory. Neither an interrupted download nor a
/// failed verification touches the current program or its last activation record.
pub fn install(release: &Release, progress: impl FnMut(InstallProgress)) -> Result<()> {
    let root = cache()?;
    let running = std::env::current_exe().map_err(|e| e.to_string())?;
    stage_with_progress(
        &root,
        &running,
        VERSION,
        release,
        progress,
        |name, info, target, report| {
            let url = raw_url(&release.commit, &format!("release/{name}"));
            let mut res = response(&url)?;
            let reader = res.body_mut().with_config().limit(info.bytes + 1).reader();
            let out = fs::File::create(target).map_err(|e| e.to_string())?;
            copy_download(reader, out, info.bytes, report)
        },
    )
}

#[cfg(test)]
fn stage_release(
    root: &Path,
    running: &Path,
    installed_version: &str,
    release: &Release,
    mut fetch: impl FnMut(&str, &FileInfo) -> Result<Vec<u8>>,
) -> Result<()> {
    stage_with_progress(
        root,
        running,
        installed_version,
        release,
        |_| {},
        |name, info, target, report| {
            let bytes = fetch(name, info)?;
            let out = fs::File::create(target).map_err(|e| e.to_string())?;
            copy_download(bytes.as_slice(), out, info.bytes, report)
        },
    )
}

fn stage_with_progress(
    root: &Path,
    running: &Path,
    installed_version: &str,
    release: &Release,
    mut progress: impl FnMut(InstallProgress),
    mut fetch: impl FnMut(&str, &FileInfo, &Path, &mut dyn FnMut(u64)) -> Result<()>,
) -> Result<()> {
    progress(InstallProgress::Preparing);
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let m = verify_signed(&release.raw, &release.signature)?;
    if version(&m.latest_version)? <= version(installed_version)? {
        return Err("Not a newer release".into());
    }
    let old = active(&root);
    if let Some(a) = &old
        && valid_hex(&a.current, 64)
        && let Ok(installed) = verify_dir(&root.join(&a.current), &a.current)
        && version(&installed.latest_version)? > version(&m.latest_version)?
    {
        return Err("A newer version is already staged".into());
    }
    let id = sha256_hex(&release.raw);
    let dest = root.join(&id);
    if !dest.exists() {
        let stage = tempfile::tempdir_in(&root).map_err(|e| e.to_string())?;
        let mut missing = Vec::new();
        for (name, info) in &m.files {
            let target = stage.path().join(name);
            fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
            let local = if name == EXE {
                running.to_path_buf()
            } else {
                running.parent().unwrap().join(name)
            };
            if verified(&local, info).is_ok() {
                fs::copy(local, target).map_err(|e| e.to_string())?;
            } else {
                missing.push((name, info, target));
            }
        }
        let total: u64 = missing.iter().map(|(_, info, _)| info.bytes).sum();
        let mut completed = 0;
        for (name, info, target) in missing {
            progress(InstallProgress::Downloading {
                received: completed,
                total,
            });
            fetch(name, info, &target, &mut |n| {
                progress(InstallProgress::Downloading {
                    received: completed + n,
                    total,
                })
            })?;
            completed += info.bytes;
        }
        progress(InstallProgress::Verifying);
        fs::write(stage.path().join(META), &release.raw)
            .and_then(|_| fs::write(stage.path().join(SIG), &release.signature))
            .map_err(|e| e.to_string())?;
        verify_dir(stage.path(), &id)?;
        fs::rename(stage.path(), &dest).map_err(|e| e.to_string())?;
    }
    progress(InstallProgress::Verifying);
    verify_dir(&dest, &id)?;
    progress(InstallProgress::Installing);
    if old.as_ref().is_some_and(|a| a.current == id) {
        return Ok(());
    }
    activate(
        &root,
        &Active {
            current: id,
            previous: old.map(|a| a.current),
        },
    )
}
/// Existing shortcuts and the portable EXE remain the launcher/fallback. Run only
/// a verified newer viewer; require a real UI frame before retiring the launcher.
pub fn launch_active() -> bool {
    if std::env::var_os("R1_UPDATE_CHILD").is_some() {
        return false;
    }
    let Ok(root) = cache() else {
        return false;
    };
    let Some(state) = active(&root) else {
        return false;
    };
    for id in std::iter::once(&state.current).chain(state.previous.as_ref()) {
        if !valid_hex(id, 64) {
            continue;
        }
        let dir = root.join(id);
        let Ok(m) = verify_dir(&dir, id) else {
            continue;
        };
        if version(&m.latest_version).ok() <= version(VERSION).ok() {
            continue;
        }
        let Ok(ack) = tempfile::Builder::new().prefix("ready-").tempfile_in(&root) else {
            break;
        };
        let Ok(mut child) = Command::new(dir.join(EXE))
            .args(std::env::args_os().skip(1))
            .env("R1_UPDATE_CHILD", ack.path().file_name().unwrap())
            .spawn()
        else {
            continue;
        };
        let start = Instant::now();
        loop {
            if ack.as_file().metadata().is_ok_and(|m| m.len() == 1) {
                if id != &state.current && active(&root).is_some_and(|a| a.current == state.current)
                {
                    let _ = activate(
                        &root,
                        &Active {
                            current: id.clone(),
                            previous: None,
                        },
                    );
                }
                return true;
            }
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(45) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(75));
        }
    }
    false
}
pub fn acknowledge_frame() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Ok(name) = std::env::var("R1_UPDATE_CHILD")
            && name.starts_with("ready-")
            && name.len() < 64
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && let Ok(root) = cache()
            && let Ok(mut file) = fs::OpenOptions::new().write(true).open(root.join(name))
        {
            let _ = file.write_all(b"1");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamed_bytes_drive_progress_and_never_claim_activation() {
        let bytes = vec![0x42; 250_000];
        let mut output = Vec::new();
        let mut reports = Vec::new();
        copy_download(
            bytes.as_slice(),
            &mut output,
            bytes.len() as u64,
            &mut |n| reports.push(n),
        )
        .unwrap();
        assert_eq!(output, bytes);
        assert!(reports.len() > 1 && reports.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(reports.last(), Some(&250_000));
        for (received, expected) in [(0, 0), (62_500, 25), (125_000, 50), (250_000, 99)] {
            assert_eq!(
                InstallProgress::Downloading {
                    received,
                    total: 250_000
                }
                .percent(),
                expected
            );
        }
        assert_eq!(InstallProgress::Verifying.percent(), 99);
        assert_eq!(InstallProgress::Installing.percent(), 99);
        assert!(copy_download(&b"abc"[..], Vec::new(), 4, &mut |_| {}).is_err());
        assert!(copy_download(&b"abc"[..], Vec::new(), 2, &mut |_| {}).is_err());
    }

    #[test]
    fn validates_release_versions_and_ids() {
        assert!(version("1.10.0").unwrap() > version("1.9.9").unwrap());
        for bad in ["", "01.0.0", "1.0.0-beta", "1.2", "a/b", "1.2.65536"] {
            assert!(version(bad).is_err());
        }
        assert!(!valid_hex("../release", 10));
    }

    #[test]
    #[ignore = "requires a real signed local release preview"]
    fn signed_release_stages_atomically_and_rejects_damage() {
        let source = Path::new("update-release");
        let raw = fs::read(source.join(META)).unwrap();
        let signature = fs::read(source.join(SIG)).unwrap();
        let manifest = verify_signed(&raw, &signature).unwrap();
        let mut altered = raw.clone();
        altered.push(b' ');
        assert!(verify_signed(&altered, &signature).is_err());
        let release = Release {
            manifest,
            raw,
            signature,
            commit: String::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = root.join("old-viewer.exe");
        fs::write(&old, b"previous version left in place").unwrap();
        let previous = Active {
            current: "1".repeat(64),
            previous: None,
        };
        activate(root, &previous).unwrap();
        let pointer = fs::read(root.join("active.json")).unwrap();
        assert!(stage_release(root, &old, "0.0.0", &release, |_, _| Ok(vec![1])).is_err());
        assert!(
            stage_release(root, &old, "0.0.0", &release, |_, _| Err(
                "Network offline".into()
            ))
            .is_err()
        );
        assert_eq!(fs::read(root.join("active.json")).unwrap(), pointer);
        stage_release(root, &old, "0.0.0", &release, |name, _| {
            fs::read(source.join(name)).map_err(|e| e.to_string())
        })
        .unwrap();
        let state = active(root).unwrap();
        assert_eq!(state.previous.as_deref(), Some(previous.current.as_str()));
        let dest = root.join(&state.current);
        verify_dir(&dest, &state.current).unwrap();
        fs::write(dest.join(EXE), b"damaged").unwrap();
        assert!(verify_dir(&dest, &state.current).is_err());
        assert_eq!(fs::read(old).unwrap(), b"previous version left in place");
        assert!(
            stage_release(
                root,
                Path::new("missing"),
                &release.manifest.latest_version,
                &release,
                |_, _| panic!("downgrade")
            )
            .is_err()
        );
    }
}
