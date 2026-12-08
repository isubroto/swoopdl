//! Managed Kelpie protocol 1 binary and eD2k bootstrap lists.
use std::path::{Path, PathBuf};

use sdl_engine::{Ed2kOptions, Options};
use sha2::{Digest, Sha256};

use crate::{Error, Installed, fetch_verified, put};

const VERSION: &str = "v0.2.0";

pub fn session_dir() -> Option<PathBuf> {
    sdl_ipc::data_dir().map(|dir| dir.join("ed2k"))
}

// Digests from the upstream v0.2.0 release. Never execute a different download.
fn asset() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some((
            "kelpie-windows-amd64.exe",
            "107749a8306bc96ab2310f8af096e1561bc727f744885893c1d6877ba9120d6d",
        )),
        ("windows", "aarch64") => Some((
            "kelpie-windows-arm64.exe",
            "91beabd1a7ae6bf1e3144fde497ac0e045fa1d2f04f6cd41d01c8cf93d2a1cc0",
        )),
        ("linux", "x86_64") => Some((
            "kelpie-linux-amd64",
            "6890792c987c9f1a379f63bcf4163e88ff7341da3d1b8275e52ab601d6045918",
        )),
        ("linux", "aarch64") => Some((
            "kelpie-linux-arm64",
            "6cbec827b665d2f631c8ede5d1134b6f3810223237aab83e2073dbd04c2d987f",
        )),
        ("macos", "x86_64") => Some((
            "kelpie-darwin-amd64",
            "0b5bc5a0912e5e2f12f7896efa5baf598a3ebb5085c6d2ec9f6d3e01fa2e869e",
        )),
        ("macos", "aarch64") => Some((
            "kelpie-darwin-arm64",
            "60b1f55213d56f22a89e115db836abe7fadadbaf2ed72fd5855e75d817a5e166",
        )),
        _ => None,
    }
}

pub fn installed(dir: &Path) -> Option<PathBuf> {
    let (name, _) = asset()?;
    let root = dir.join("kelpie");
    let manifest = std::fs::read(root.join("current.json")).ok()?;
    let current: Installed = serde_json::from_slice(&manifest).ok()?;
    let path = root.join(VERSION).join(name);
    (current.version == VERSION && path.is_file()).then_some(path)
}

pub async fn install(dir: &Path, net: &Options) -> Result<Installed, Error> {
    let (name, digest) =
        asset().ok_or_else(|| Error::Missing("Kelpie for this platform".into()))?;
    let mut expected = [0; 32];
    hex::decode_to_slice(digest, &mut expected).expect("pinned Kelpie SHA-256");
    let url = format!("https://github.com/XiaoYouChR/Kelpie/releases/download/{VERSION}/{name}");
    std::fs::create_dir_all(dir)?;
    // A concurrent install can prune old Kelpie versions while this transfer is running.
    let staging = tempfile::tempdir_in(dir)?;
    let path = staging.path().join(name);
    fetch_verified(&url, &path, expected, net, None).await?;
    let bytes = std::fs::read(path)?;
    if Sha256::digest(&bytes).as_slice() != expected {
        return Err(Error::BadChecksum);
    }
    put(dir, "kelpie", VERSION, name, &bytes, &url)
}

/// Local choices and legacy environment variables take precedence over managed files.
pub fn with_managed(mut options: Ed2kOptions) -> Ed2kOptions {
    if let Some(dir) = crate::tools_dir().and_then(|dir| std::path::absolute(dir).ok()) {
        if options.executable.is_none() && std::env::var_os("SWOOPDL_KELPIE").is_none() {
            options.executable = installed(&dir);
        }
        if options.server_list.is_none() && std::env::var_os("SWOOPDL_ED2K_SERVER_LIST").is_none() {
            options.server_list = cached_list(&dir, "server.met");
        }
        if options.node_list.is_none() {
            options.node_list = cached_list(&dir, "nodes.dat");
        }
    }
    options
}

fn cached_list(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = dir.join("kelpie").join(name);
    path.is_file().then_some(path)
}

fn list_name(kad: bool) -> &'static str {
    if kad { "nodes.dat" } else { "server.met" }
}

pub async fn refresh_stale_list(dir: &Path, net: &Options, kad: bool) -> Result<(), Error> {
    let fresh = cached_list(dir, list_name(kad))
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < std::time::Duration::from_secs(86400));
    if fresh {
        return Ok(());
    }
    refresh_list(dir, net, kad).await
}

/// Refresh the eMule Security lists used by Ghost Downloader. Keep the previous list
/// on failure and bound the response before passing it to Kelpie.
pub async fn refresh_list(dir: &Path, net: &Options, kad: bool) -> Result<(), Error> {
    let name = list_name(kad);
    let url =
        url::Url::parse(&format!("https://upd.emule-security.org/{name}")).expect("bootstrap URL");
    let client = sdl_engine::http_client(net, &url).map_err(|e| Error::Download(e.to_string()))?;
    let mut response = client.get(url).send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(Error::BadRelease(format!("{name} is too large")));
        }
        bytes.extend_from_slice(&chunk);
    }
    let valid = if kad {
        bytes.len() >= 12 && bytes[..4] == [0; 4]
    } else {
        bytes.len() >= 5 && bytes[0] == 0xe0
    };
    if !valid {
        return Err(Error::BadRelease(format!("unexpected {name} format")));
    }
    let root = dir.join("kelpie");
    std::fs::create_dir_all(&root)?;
    craft_atomic::atomic_write(&root.join(name), &bytes)?;
    Ok(())
}
