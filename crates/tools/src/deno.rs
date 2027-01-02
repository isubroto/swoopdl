//! Pinned Deno runtime for the managed yt-dlp helper.
use crate::{Error, Installed};
use std::{
    fs,
    path::{Path, PathBuf},
};

const VERSION: &str = "2.9.10";

// SHA-256 from the corresponding .zip.sha256sum files of denoland/deno v2.9.10.
fn asset(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    Some(match (os, arch) {
        ("windows", "x86_64") => (
            "x86_64-pc-windows-msvc",
            "a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d",
        ),
        ("windows", "aarch64") => (
            "aarch64-pc-windows-msvc",
            "e596785f62cff5b634258f31b09bb13dc4ed5d545e8a6daad387d48821ca009f",
        ),
        ("linux", "x86_64") => (
            "x86_64-unknown-linux-gnu",
            "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63",
        ),
        ("linux", "aarch64") => (
            "aarch64-unknown-linux-gnu",
            "1bd35139f9c0834e9b79d251584109cbe645954262f6378de313dae527d98e2c",
        ),
        ("macos", "x86_64") => (
            "x86_64-apple-darwin",
            "23cf3f22b41bed39eb3b417f75420125241a6813f82d2e13c582b3d7da54f26c",
        ),
        ("macos", "aarch64") => (
            "aarch64-apple-darwin",
            "ca251cc3a3e5372d6e3e45fe897f618b85b810996d23397d5c07c2581e7d0b85",
        ),
        _ => return None,
    })
}

fn path(dir: &Path) -> PathBuf {
    dir.join("deno")
        .join(VERSION)
        .join(format!("deno{}", std::env::consts::EXE_SUFFIX))
}

pub(crate) fn installed() -> Option<PathBuf> {
    let exe = path(&crate::tools_dir()?);
    exe.is_file().then_some(exe)
}

pub async fn install(dir: &Path, net: &sdl_engine::Options) -> Result<Installed, Error> {
    let (target, pin) = asset(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| Error::Missing("Deno build for this platform".into()))?;
    let exe = path(dir);
    let folder = exe.parent().expect("version directory");
    fs::create_dir_all(folder)?;
    let url =
        format!("https://github.com/denoland/deno/releases/download/v{VERSION}/deno-{target}.zip");
    let mut hash = [0u8; 32];
    hex::decode_to_slice(pin, &mut hash).map_err(|_| Error::BadChecksum)?;
    let stage = tempfile::tempdir_in(folder)?;
    let archive = stage.path().join("deno.zip");
    crate::fetch_verified(&url, &archive, hash, net, None).await?;
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?)
        .map_err(|e| Error::BadRelease(e.to_string()))?;
    let mut entry = zip
        .by_name(&format!("deno{}", std::env::consts::EXE_SUFFIX))
        .map_err(|e| Error::BadRelease(e.to_string()))?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    std::io::copy(&mut entry, &mut file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    file.as_file().sync_all()?;
    file.persist(&exe).map_err(|e| e.error)?;
    Ok(Installed {
        version: VERSION.into(),
        exe,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn pinned_platforms() {
        for os in ["windows", "linux", "macos"] {
            for arch in ["x86_64", "aarch64"] {
                let (name, hash) = super::asset(os, arch).unwrap();
                assert!(name.starts_with(arch));
                assert_eq!(hex::decode(hash).unwrap().len(), 32);
            }
        }
        assert!(super::asset("unknown", "unknown").is_none());
    }
    #[tokio::test]
    #[ignore = "downloads the pinned Deno archive into a temporary directory"]
    async fn verify_install() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = super::install(tmp.path(), &crate::net(sdl_engine::Proxy::System))
            .await
            .unwrap();
        let mut cmd = std::process::Command::new(tool.exe);
        cmd.arg("--version");
        let out = crate::proc::output(cmd, "deno", std::time::Duration::from_secs(10)).unwrap();
        assert!(String::from_utf8_lossy(&out).starts_with(&format!("deno {}", super::VERSION)));
    }
}
