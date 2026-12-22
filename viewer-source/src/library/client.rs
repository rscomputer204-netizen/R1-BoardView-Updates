//! The user side of the online library: read the public catalog (no token),
//! download a model's files on demand into a local cache, verify them, and
//! report what is already on this computer.
use super::catalog::{CATALOG_PATH, Catalog, FileKind, LibraryFile, Model};
use super::public_http::{DEFAULT_REPO, agent};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Where downloaded models live: `%LOCALAPPDATA%\R1 IT LAB\BoardViewer\Library`.
pub fn library_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BOARDVIEWER_LIBRARY_HOME") {
        return PathBuf::from(dir);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("R1 IT LAB")
        .join("BoardViewer")
        .join("Library")
}

/// Catalog as fetched for the user.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub catalog: Catalog,
    /// Shown from the last saved copy because GitHub could not be reached.
    pub offline: bool,
}

/// Read the catalog without a token. Uses the API with an ETag (a 304 costs no
/// rate limit), then the raw CDN copy, then the last copy saved on disk.
pub fn fetch_catalog(dir: &Path) -> Result<Fetched, String> {
    let cached = dir.join("catalog.json");
    let etag_file = dir.join("catalog.etag");
    let api = format!("https://api.github.com/repos/{DEFAULT_REPO}/contents/{CATALOG_PATH}");
    let agent = agent();
    let mut request = agent
        .get(&api)
        .header("Accept", "application/vnd.github.raw+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    let etag = std::fs::read_to_string(&etag_file).ok();
    if cached.is_file()
        && let Some(etag) = etag.as_deref()
    {
        request = request.header("If-None-Match", etag.trim());
    }
    let mut fresh = None;
    let mut not_modified = false;
    let mut problem = String::new();
    match request.call() {
        Ok(mut response) => {
            let status = response.status().as_u16();
            if status == 304 {
                not_modified = true;
            } else if status == 200 {
                let tag = response
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                if let Ok(text) = response.body_mut().read_to_string() {
                    fresh = Some((text, tag));
                }
            } else if status == 404 {
                // No catalog yet: an empty library.
                fresh = Some((String::new(), None));
            } else {
                problem = format!("GitHub answered {status}");
            }
        }
        Err(error) => problem = error.to_string(),
    }
    if fresh.is_none() && !not_modified {
        // API limit reached or blocked: the raw copy (may lag a few minutes).
        let raw = format!("https://raw.githubusercontent.com/{DEFAULT_REPO}/HEAD/{CATALOG_PATH}");
        if let Ok(mut response) = agent.get(&raw).call()
            && response.status().as_u16() == 200
            && let Ok(text) = response.body_mut().read_to_string()
        {
            fresh = Some((text, None));
        }
    }
    if let Some((text, tag)) = fresh {
        let catalog = Catalog::parse(&text)?;
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&cached, &text);
        match tag {
            Some(tag) => {
                let _ = std::fs::write(&etag_file, tag);
            }
            None => {
                let _ = std::fs::remove_file(&etag_file);
            }
        }
        return Ok(Fetched {
            catalog,
            offline: false,
        });
    }
    let text = std::fs::read_to_string(&cached).map_err(|_| {
        format!(
            "The online library could not be reached ({problem}). Check the internet connection."
        )
    })?;
    Ok(Fetched {
        catalog: Catalog::parse(&text)?,
        offline: !not_modified,
    })
}

/// What this computer has of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalStatus {
    NotDownloaded,
    Downloaded,
    /// Downloaded, but the admin has replaced a file since.
    UpdateAvailable,
}

/// Written next to the files after a verified download.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Installed {
    #[serde(default)]
    title: String,
    board: Option<String>,
    pdf: Option<String>,
    board_sha256: Option<String>,
    pdf_sha256: Option<String>,
}

/// Offline rows are reconstructed from completed local receipts, not the online catalog.
#[derive(Debug, Clone)]
pub struct OfflineModel {
    pub id: String,
    pub title: String,
    pub board: Option<PathBuf>,
    pub pdf: Option<PathBuf>,
}

fn cached_asset(folder: &Path, name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.file_name()? != path.as_os_str() || name.contains([':', '/', '\\']) {
        return None;
    }
    let full = folder.join(name);
    let metadata = std::fs::symlink_metadata(&full).ok()?;
    metadata.is_file().then_some(full)
}

pub fn offline_models(dir: &Path) -> Vec<OfflineModel> {
    let mut rows = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir.join("models")) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let folder = entry.path();
        let id = entry.file_name().to_string_lossy().into_owned();
        if id.ends_with(".part") {
            continue;
        }
        let receipt = folder.join("installed.json");
        let Ok(metadata) = std::fs::symlink_metadata(&receipt) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > 65536 {
            continue;
        }
        let Some(local) = std::fs::read(&receipt)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Installed>(&bytes).ok())
        else {
            continue;
        };
        let board = local
            .board
            .as_deref()
            .and_then(|name| cached_asset(&folder, name));
        let pdf = local
            .pdf
            .as_deref()
            .and_then(|name| cached_asset(&folder, name));
        if (board.is_none() && pdf.is_none())
            || board.is_some() != local.board.is_some()
            || pdf.is_some() != local.pdf.is_some()
        {
            continue;
        }
        let title = if local.title.trim().is_empty() {
            board
                .as_ref()
                .or(pdf.as_ref())
                .and_then(|path| path.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| id.clone())
        } else {
            local.title
        };
        rows.push((
            metadata.modified().ok(),
            OfflineModel {
                id,
                title,
                board,
                pdf,
            },
        ));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    rows.into_iter().map(|(_, row)| row).collect()
}

pub fn model_dir(dir: &Path, model: &Model) -> PathBuf {
    dir.join("models").join(&model.id)
}

fn installed(dir: &Path, model: &Model) -> Option<Installed> {
    let text = std::fs::read_to_string(model_dir(dir, model).join("installed.json")).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn local_status(dir: &Path, model: &Model) -> LocalStatus {
    let Some(local) = installed(dir, model) else {
        return LocalStatus::NotDownloaded;
    };
    let folder = model_dir(dir, model);
    let present = |name: &Option<String>| name.as_ref().is_none_or(|n| folder.join(n).is_file());
    if !present(&local.board) || !present(&local.pdf) {
        return LocalStatus::NotDownloaded;
    }
    let same = |file: Option<&LibraryFile>, sha: &Option<String>| {
        file.map(|f| f.sha256.as_str()) == sha.as_deref()
    };
    if same(model.board.as_ref(), &local.board_sha256)
        && same(model.pdf.as_ref(), &local.pdf_sha256)
    {
        LocalStatus::Downloaded
    } else {
        LocalStatus::UpdateAvailable
    }
}

/// Paths of a downloaded model's files.
pub fn local_files(dir: &Path, model: &Model) -> (Option<PathBuf>, Option<PathBuf>) {
    let folder = model_dir(dir, model);
    let Some(local) = installed(dir, model) else {
        return (None, None);
    };
    let path = |name: Option<String>| name.map(|n| folder.join(n)).filter(|p| p.is_file());
    (path(local.board), path(local.pdf))
}

/// Remove a model's downloaded files.
pub fn delete_local(dir: &Path, model: &Model) -> Result<(), String> {
    let folder = model_dir(dir, model);
    if folder.exists() {
        std::fs::remove_dir_all(&folder).map_err(|e| format!("Could not delete the files: {e}"))?;
    }
    Ok(())
}

/// Download every file of `model`, verify its SHA-256 and replace any older
/// copy only when all files arrived. `progress(done, total)` is called as
/// bytes arrive; setting `cancel` stops the download and leaves nothing behind.
pub fn download(
    dir: &Path,
    model: &Model,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let folder = model_dir(dir, model);
    let staging = folder.with_extension("part");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Cannot create the library folder: {e}"))?;
    let result = (|| {
        let total = model.total_size();
        let mut done = 0;
        let mut local = Installed {
            title: model.title.clone(),
            ..Installed::default()
        };
        for kind in [FileKind::Board, FileKind::Pdf] {
            let Some(file) = model.file(kind) else {
                continue;
            };
            fetch_file(
                file,
                &staging.join(&file.name),
                &mut |n| {
                    done += n;
                    progress(done, total);
                },
                cancel,
            )?;
            match kind {
                FileKind::Board => {
                    local.board = Some(file.name.clone());
                    local.board_sha256 = Some(file.sha256.clone());
                }
                FileKind::Pdf => {
                    local.pdf = Some(file.name.clone());
                    local.pdf_sha256 = Some(file.sha256.clone());
                }
            }
        }
        let text = serde_json::to_string_pretty(&local).map_err(|e| e.to_string())?;
        std::fs::write(staging.join("installed.json"), text).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::rename(&staging, &folder)
            .map_err(|e| format!("Could not finish the download: {e}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

pub(super) fn fetch_file(
    file: &LibraryFile,
    target: &Path,
    progress: &mut dyn FnMut(u64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut response = agent()
        .get(&file.url)
        .call()
        .map_err(|e| format!("Download failed ({e}). Check the internet connection."))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!(
            "Download of \"{}\" failed (HTTP {status}).",
            file.original_name
        ));
    }
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(file.size.max(1) + 1024 * 1024)
        .reader();
    let mut out =
        std::fs::File::create(target).map_err(|e| format!("Cannot save the file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Download cancelled.".into());
        }
        let n = reader
            .read(&mut buffer)
            .map_err(|e| format!("Download interrupted ({e})."))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        out.write_all(&buffer[..n])
            .map_err(|e| format!("Cannot save the file: {e}"))?;
        progress(n as u64);
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if digest != file.sha256 {
        return Err(format!(
            "\"{}\" arrived damaged (checksum mismatch); please try again.",
            file.original_name
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(board_sha: &str) -> Model {
        Model {
            id: "test-model-abc123".into(),
            title: "Test".into(),
            description: String::new(),
            added: String::new(),
            updated: String::new(),
            match_info: None,
            release_id: 1,
            tag: "m-test".into(),
            board: Some(LibraryFile {
                name: "board.cad".into(),
                original_name: "board.cad".into(),
                size: 3,
                sha256: board_sha.into(),
                url: String::new(),
                asset_id: 1,
            }),
            pdf: None,
        }
    }

    #[test]
    fn offline_index_reads_legacy_and_new_receipts_without_an_online_catalog() {
        let cache = tempfile::tempdir().unwrap();
        let root = cache.path().join("models");
        let setup = |id: &str, receipt: serde_json::Value| {
            let folder = root.join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("installed.json"), receipt.to_string()).unwrap();
            for name in ["board.cad", "scheme.pdf"] {
                std::fs::write(folder.join(name), b"test fixture").unwrap();
            }
        };
        setup(
            "pair",
            serde_json::json!({"title":"Quanta Demo", "board":"board.cad", "pdf":"scheme.pdf"}),
        );
        setup("legacy", serde_json::json!({"pdf":"scheme.pdf"}));
        setup("board-only", serde_json::json!({"board":"board.cad"}));
        setup("unfinished.part", serde_json::json!({"pdf":"scheme.pdf"}));
        setup(
            "incomplete",
            serde_json::json!({"board":"board.cad", "pdf":"absent.pdf"}),
        );
        setup(
            "invalid-path",
            serde_json::json!({"pdf":"../pair/scheme.pdf"}),
        );
        let rows = offline_models(cache.path());
        assert_eq!(rows.len(), 3);
        let pair = rows.iter().find(|r| r.id == "pair").unwrap();
        assert_eq!(pair.title, "Quanta Demo");
        assert!(pair.board.as_ref().unwrap().is_file() && pair.pdf.as_ref().unwrap().is_file());
        assert!(
            rows.iter()
                .any(|r| r.id == "legacy" && r.title == "scheme" && r.board.is_none())
        );
        std::fs::remove_dir_all(root.join("pair")).unwrap();
        assert_eq!(offline_models(cache.path()).len(), 2);
    }

    #[test]
    fn local_status_tracks_downloads_and_updates() {
        let dir = std::env::temp_dir().join(format!("r1-library-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let current = model("aaa");
        assert_eq!(local_status(&dir, &current), LocalStatus::NotDownloaded);
        let folder = model_dir(&dir, &current);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("board.cad"), b"abc").unwrap();
        let installed = Installed {
            board: Some("board.cad".into()),
            board_sha256: Some("aaa".into()),
            ..Default::default()
        };
        std::fs::write(
            folder.join("installed.json"),
            serde_json::to_string(&installed).unwrap(),
        )
        .unwrap();
        assert_eq!(local_status(&dir, &current), LocalStatus::Downloaded);
        assert_eq!(
            local_files(&dir, &current).0,
            Some(folder.join("board.cad"))
        );
        // The admin replaced the board: an update is offered.
        assert_eq!(
            local_status(&dir, &model("bbb")),
            LocalStatus::UpdateAvailable
        );
        // A missing file means it must be downloaded again.
        std::fs::remove_file(folder.join("board.cad")).unwrap();
        assert_eq!(local_status(&dir, &current), LocalStatus::NotDownloaded);
        delete_local(&dir, &current).unwrap();
        assert!(!folder.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
