//! Hugging Face repository metadata, selection, and immutable download descriptions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use sdl_engine::verify::{Algo, Hash};
use serde::{Deserialize, Serialize};
use url::Url;

pub const DEFAULT_ENDPOINT: &str = "https://huggingface.co";
pub const MIRROR_ENDPOINT: &str = "https://hf-mirror.com";
const MAX_BODY: usize = 32 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Model,
    Dataset,
}

impl Kind {
    pub fn api(self) -> &'static str {
        match self {
            Self::Model => "models",
            Self::Dataset => "datasets",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Model => crate::i18n::t("Models"),
            Self::Dataset => crate::i18n::t("Datasets"),
        }
    }
}

/// Only nonsecret preferences are persisted. Credentials live in the browser's session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub endpoint: String,
    pub folder: String,
    pub lm_studio: bool,
    pub kind: Kind,
}

pub fn endpoint(input: &str) -> Result<Url, String> {
    let url = Url::parse(input.trim())
        .map_err(|_| crate::i18n::t("Enter a valid HTTPS Hub server.").to_owned())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(crate::i18n::t(
            "The Hub server must be an HTTPS origin without credentials, query, or path.",
        )
        .into());
    }
    Ok(url)
}

pub fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 2048
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            !part.is_empty()
                && part.len() <= 200
                && !matches!(part, "." | "..")
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
                )
                && !stem
                    .strip_prefix("COM")
                    .or_else(|| stem.strip_prefix("LPT"))
                    .is_some_and(|s| {
                        matches!(
                            s,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    })
        })
}

fn valid_id(id: &str) -> bool {
    let parts: Vec<_> = id.split('/').collect();
    (1..=2).contains(&parts.len())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 96
                && !p.starts_with('.')
                && !p.ends_with('.')
                && !p.contains("..")
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                && safe_path(p)
        })
}

fn decoded(s: &str) -> Result<String, String> {
    percent_encoding::percent_decode_str(s)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| crate::i18n::t("Invalid repository link.").into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoRef {
    pub kind: Kind,
    pub id: String,
    pub revision: String,
    pub path: Option<String>,
}

impl RepoRef {
    pub fn parse(input: &str, kind: Kind, server: &str) -> Result<Self, String> {
        let invalid = || crate::i18n::t("Enter a Hub repository ID or repository link.").to_owned();
        let input = input.trim();
        if input.contains("://") {
            // Check before Url normalizes dot segments. Encoded path components are checked too.
            let raw_path = input
                .split_once("://")
                .and_then(|(_, s)| s.split_once('/'))
                .map(|(_, p)| p.split(['?', '#']).next().unwrap_or(""))
                .ok_or_else(invalid)?;
            let raw = decoded(raw_path)?;
            if !safe_path(raw.trim_end_matches('/')) {
                return Err(invalid());
            }
            let url = Url::parse(input).map_err(|_| invalid())?;
            let selected = endpoint(server)?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || !(url.origin() == selected.origin()
                    || [DEFAULT_ENDPOINT, MIRROR_ENDPOINT]
                        .iter()
                        .any(|s| Url::parse(s).unwrap().origin() == url.origin()))
            {
                return Err(invalid());
            }
            let owned: Vec<String> = raw_path
                .trim_end_matches('/')
                .split('/')
                .map(decoded)
                .collect::<Result<_, _>>()?;
            let mut parts: Vec<&str> = owned.iter().map(String::as_str).collect();
            let kind = if parts.first() == Some(&"datasets") {
                parts.remove(0);
                Kind::Dataset
            } else {
                Kind::Model
            };
            if parts.len() < 2 {
                return Err(invalid());
            }
            if matches!(
                parts[0],
                "spaces"
                    | "settings"
                    | "models"
                    | "docs"
                    | "collections"
                    | "organizations"
                    | "api"
                    | "blog"
            ) {
                return Err(invalid());
            }
            let id = format!("{}/{}", parts[0], parts[1]);
            if !valid_id(&id) {
                return Err(invalid());
            }
            let (revision, path) = if parts.len() > 2 {
                if parts.len() < 4 || !matches!(parts[2], "tree" | "blob" | "resolve") {
                    return Err(invalid());
                }
                let path = (parts.len() > 4).then(|| parts[4..].join("/"));
                (parts[3].to_owned(), path)
            } else {
                ("main".into(), None)
            };
            return Ok(Self {
                kind,
                id,
                revision,
                path,
            });
        }
        let (kind, id) = input
            .strip_prefix("datasets/")
            .map_or((kind, input), |id| (Kind::Dataset, id));
        if !valid_id(id) {
            return Err(invalid());
        }
        Ok(Self {
            kind,
            id: id.into(),
            revision: "main".into(),
            path: None,
        })
    }

    fn api_url(&self, server: &str) -> Result<Url, String> {
        let mut url = endpoint(server)?;
        {
            let mut p = url.path_segments_mut().map_err(|_| "Invalid endpoint")?;
            p.clear().push("api").push(self.kind.api());
            for part in self.id.split('/') {
                p.push(part);
            }
            p.push("revision").push(&self.revision);
        }
        url.query_pairs_mut().append_pair("blobs", "true");
        Ok(url)
    }

    pub fn file_url(&self, server: &str, path: &str) -> Result<Url, String> {
        if !valid_id(&self.id)
            || !safe_path(path)
            || self.revision.is_empty()
            || self.revision.chars().any(char::is_control)
        {
            return Err(crate::i18n::t("Invalid repository file path.").into());
        }
        let mut url = endpoint(server)?;
        {
            let mut p = url.path_segments_mut().map_err(|_| "Invalid endpoint")?;
            p.clear();
            if self.kind == Kind::Dataset {
                p.push("datasets");
            }
            for part in self.id.split('/') {
                p.push(part);
            }
            p.push("resolve").push(&self.revision);
            for part in path.split('/') {
                p.push(part);
            }
        }
        url.query_pairs_mut().append_pair("download", "true");
        Ok(url)
    }
}

#[derive(Clone, Debug)]
pub struct RepoFile {
    pub path: String,
    pub size: Option<u64>,
    pub sha256: Option<Hash>,
}
#[derive(Clone, Debug)]
pub struct Repo {
    pub reference: RepoRef,
    pub files: Vec<RepoFile>,
    pub gated: bool,
    pub private: bool,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Hit {
    pub id: String,
    #[serde(default)]
    pub downloads: u64,
}
#[derive(Clone, Debug)]
pub struct Variant {
    pub label: String,
    pub paths: BTreeSet<String>,
    pub bytes: u64,
}

pub fn variants(files: &[RepoFile]) -> Vec<Variant> {
    static SHARD: OnceLock<regex::Regex> = OnceLock::new();
    let shard = SHARD.get_or_init(|| regex::Regex::new(r"(?i)-\d{5}-of-\d{5}(\.gguf)$").unwrap());
    let mut groups: BTreeMap<String, Variant> = BTreeMap::new();
    for file in files.iter().filter(|f| {
        f.path.to_ascii_lowercase().ends_with(".gguf")
            && !f.path.to_ascii_lowercase().contains("mmproj")
    }) {
        // Group by full model stem, not just quantization: unrelated Q4 files are alternatives.
        let key = shard.replace(&file.path, "$1").into_owned();
        let group = groups.entry(key.clone()).or_insert_with(|| Variant {
            label: key,
            paths: BTreeSet::new(),
            bytes: 0,
        });
        group.paths.insert(file.path.clone());
        group.bytes = group.bytes.saturating_add(file.size.unwrap_or(0));
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by_key(|v| {
        (
            !v.label.to_ascii_uppercase().contains("Q4_K_M"),
            v.label.clone(),
        )
    });
    groups
}

pub fn suggested(files: &[RepoFile], kind: Kind, path: Option<&str>) -> BTreeSet<String> {
    if let Some(path) = path {
        return files
            .iter()
            .filter(|f| f.path == path || f.path.starts_with(&format!("{path}/")))
            .map(|f| f.path.clone())
            .collect();
    }
    if kind == Kind::Model {
        let groups = variants(files);
        if let Some(first) = groups.first() {
            let mut paths = first.paths.clone();
            if let Some(vision) = files
                .iter()
                .filter(|f| {
                    f.path.to_ascii_lowercase().contains("mmproj")
                        && f.path.to_ascii_lowercase().ends_with(".gguf")
                })
                .min_by_key(|f| (!f.path.to_ascii_lowercase().contains("f16"), &f.path))
            {
                paths.insert(vision.path.clone());
            }
            return paths;
        }
    }
    let safetensors = files.iter().any(|f| f.path.ends_with(".safetensors"));
    files
        .iter()
        .filter(|f| {
            if f.path == ".gitattributes" {
                return false;
            }
            if kind == Kind::Dataset {
                return true;
            }
            let lower = f.path.to_ascii_lowercase();
            let alternate = [
                "onnx/",
                "openvino/",
                "coreml/",
                "original/",
                "tflite/",
                "tensorrt/",
            ]
            .iter()
            .any(|s| lower.starts_with(s));
            !alternate
                && !(safetensors
                    && [".bin", ".pt", ".pth", ".ckpt"]
                        .iter()
                        .any(|s| lower.ends_with(s)))
        })
        .map(|f| f.path.clone())
        .collect()
}

fn decode_repo(mut reference: RepoRef, data: serde_json::Value) -> Result<Repo, String> {
    let sha = data
        .get("sha")
        .and_then(|v| v.as_str())
        .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| crate::i18n::t("The Hub did not return a repository commit.").to_owned())?;
    reference.revision = sha.to_owned();
    let gated = data
        .get("gated")
        .is_some_and(|v| v == true || v.as_str().is_some_and(|s| s != "false"));
    let siblings = data
        .get("siblings")
        .and_then(|v| v.as_array())
        .ok_or_else(|| crate::i18n::t("The Hub did not return a file list.").to_owned())?;
    if siblings.len() > 100_000 {
        return Err(crate::i18n::t("This repository has too many files to display.").into());
    }
    let mut files = Vec::new();
    let mut names = BTreeSet::new();
    for sibling in siblings {
        let path = sibling
            .get("rfilename")
            .and_then(|v| v.as_str())
            .ok_or_else(|| crate::i18n::t("Invalid repository file path.").to_owned())?;
        if !safe_path(path) || !names.insert(path.to_lowercase()) {
            return Err(
                crate::i18n::t("The repository contains unsafe or conflicting filenames.").into(),
            );
        }
        let lfs = sibling.get("lfs");
        let size = lfs
            .and_then(|v| v.get("size"))
            .or_else(|| sibling.get("size"))
            .and_then(|v| v.as_u64());
        let sha256 = match lfs.and_then(|v| v.get("sha256")).and_then(|v| v.as_str()) {
            Some(s) => Some(
                Hash::parse(&format!("sha256:{s}"))
                    .filter(|h| h.algo == Algo::Sha256)
                    .ok_or_else(|| {
                        crate::i18n::t("The Hub returned an invalid SHA-256 checksum.").to_owned()
                    })?,
            ),
            None => None,
        };
        files.push(RepoFile {
            path: path.into(),
            size,
            sha256,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let private = data
        .get("private")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok(Repo {
        reference,
        files,
        gated,
        private,
    })
}

pub fn authorization(token: &str) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    if !token.trim().is_empty() {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", token.trim()))
            .map_err(|_| crate::i18n::t("Invalid Hub access token.").to_owned())?;
        value.set_sensitive(true);
        headers.insert(AUTHORIZATION, value);
    }
    Ok(headers)
}

async fn json(
    url: Url,
    token: &str,
    opts: &sdl_engine::Options,
) -> Result<serde_json::Value, String> {
    let client = sdl_engine::download::metadata_client(opts, &url)
        .map_err(|_| crate::i18n::t("The Hub network route could not be opened.").to_owned())?;
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .headers(authorization(token)?)
        .send()
        .await
        .map_err(|_| {
            crate::i18n::t("Could not reach the Hub. Check the server and network settings.")
                .to_owned()
        })?;
    let status = response.status();
    if matches!(status.as_u16(), 401 | 403) {
        return Err(crate::i18n::t("Access denied. Supply a read token and accept the repository's access terms on Hugging Face.").into());
    }
    if !status.is_success() {
        return Err(format!(
            "{} ({status})",
            crate::i18n::t("The Hub request failed")
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BODY as u64)
    {
        return Err(crate::i18n::t("The Hub response is too large.").into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| crate::i18n::t("The Hub response could not be read.").to_owned())?
    {
        if chunk.len() > MAX_BODY - body.len() {
            return Err(crate::i18n::t("The Hub response is too large.").into());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| crate::i18n::t("The Hub returned invalid metadata.").into())
}

pub async fn search(
    server: &str,
    kind: Kind,
    query: &str,
    token: &str,
    opts: &sdl_engine::Options,
) -> Result<Vec<Hit>, String> {
    let mut url = endpoint(server)?;
    url.set_path(&format!("/api/{}", kind.api()));
    url.query_pairs_mut()
        .append_pair("search", query.trim())
        .append_pair("limit", "30")
        .append_pair("sort", "downloads")
        .append_pair("direction", "-1");
    let data = json(url, token, opts).await?;
    let hits: Vec<Hit> = serde_json::from_value(data)
        .map_err(|_| crate::i18n::t("The Hub returned invalid search results.").to_owned())?;
    if hits.len() > 100 || hits.iter().any(|h| !valid_id(&h.id)) {
        return Err(crate::i18n::t("The Hub returned invalid search results.").into());
    }
    Ok(hits)
}

pub async fn repository(
    server: &str,
    reference: RepoRef,
    token: &str,
    opts: &sdl_engine::Options,
) -> Result<Repo, String> {
    let data = json(reference.api_url(server)?, token, opts).await?;
    decode_repo(reference, data)
}

/// No token here: a restarted job gets authorization from its original origin's session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub endpoint: String,
    pub repository: RepoRef,
    pub path: String,
    pub needs_token: bool,
}
impl Job {
    pub fn url(&self) -> Result<Url, String> {
        self.repository.file_url(&self.endpoint, &self.path)
    }
}

pub fn destination(
    root: &Path,
    reference: &RepoRef,
    path: &str,
    lm_studio: bool,
) -> Result<PathBuf, String> {
    if !root.is_absolute() || !valid_id(&reference.id) || !safe_path(path) {
        return Err(
            crate::i18n::t("Choose an absolute download folder and a safe file path.").into(),
        );
    }
    if lm_studio && (reference.kind != Kind::Model || !path.to_ascii_lowercase().ends_with(".gguf"))
    {
        return Err(crate::i18n::t("LM Studio folders support GGUF model files only.").into());
    }
    let mut dest = root.to_path_buf();
    if reference.kind == Kind::Dataset {
        dest.push("datasets");
    }
    for part in reference.id.split('/') {
        dest.push(part);
    }
    if lm_studio {
        dest.push(path.rsplit('/').next().unwrap());
    } else {
        for part in path.split('/') {
            dest.push(part);
        }
    }
    Ok(dest)
}

pub fn lm_studio_folder() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let modern = home.join(".lmstudio/models");
    let legacy = home.join(".cache/lm-studio/models");
    Some(if legacy.is_dir() && !modern.is_dir() {
        legacy
    } else {
        modern
    })
}

pub fn local_token() -> String {
    for name in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
        if let Ok(token) = std::env::var(name)
            && !token.trim().is_empty()
        {
            return token.trim().to_owned();
        }
    }
    let path = std::env::var_os("HF_TOKEN_PATH")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(|p| PathBuf::from(p).join("token")))
        .or_else(|| {
            std::env::var_os("XDG_CACHE_HOME").map(|p| PathBuf::from(p).join("huggingface/token"))
        })
        .or_else(|| dirs::home_dir().map(|p| p.join(".cache/huggingface/token")));
    path.and_then(|p| {
        use std::io::Read;
        let mut token = String::new();
        std::fs::File::open(p)
            .ok()?
            .take(8192)
            .read_to_string(&mut token)
            .ok()?;
        (token.len() < 8192).then(|| token.trim().to_owned())
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_links_keep_kind_revision_and_path() {
        let r = RepoRef::parse(
            "https://huggingface.co/datasets/owner/data/tree/v2/parquet",
            Kind::Model,
            DEFAULT_ENDPOINT,
        )
        .unwrap();
        assert_eq!(r.kind, Kind::Dataset);
        assert_eq!(r.id, "owner/data");
        assert_eq!(r.revision, "v2");
        assert_eq!(r.path.as_deref(), Some("parquet"));
        let r = RepoRef::parse(
            "https://huggingface.co/owner/model/blob/main/file.gguf?download=true#files",
            Kind::Model,
            DEFAULT_ENDPOINT,
        )
        .unwrap();
        assert_eq!(r.path.as_deref(), Some("file.gguf"));
        assert!(
            RepoRef::parse(
                "https://evil.test/owner/model",
                Kind::Model,
                DEFAULT_ENDPOINT
            )
            .is_err()
        );
        assert!(RepoRef::parse("owner/../model", Kind::Model, DEFAULT_ENDPOINT).is_err());
    }

    #[test]
    fn destinations_refuse_traversal_and_windows_aliases() {
        for path in [
            "../escape",
            "/absolute",
            "C:/escape",
            "dir\\escape",
            "dir/../escape",
            "dir/CON.txt",
            "dir/name.",
            "file:stream",
            "dir//file",
        ] {
            assert!(!safe_path(path), "{path}");
        }
        assert!(safe_path("Q4_K_M/model-00001-of-00002.gguf"));
        assert!(endpoint("http://huggingface.co").is_err());
        assert!(endpoint("https://user:secret@huggingface.co").is_err());
        assert!(endpoint("https://huggingface.co/?token=secret").is_err());
    }

    fn file(path: &str) -> RepoFile {
        RepoFile {
            path: path.into(),
            size: Some(10),
            sha256: None,
        }
    }

    #[test]
    fn gguf_groups_keep_shards_together_but_not_unrelated_models() {
        let files = vec![
            file("a-Q4_K_M-00001-of-00002.gguf"),
            file("a-Q4_K_M-00002-of-00002.gguf"),
            file("b-Q4_K_M.gguf"),
            file("a-Q8_0.gguf"),
        ];
        let groups = variants(&files);
        assert_eq!(groups.len(), 3);
        assert_eq!(
            groups
                .iter()
                .find(|v| v.paths.len() == 2)
                .unwrap()
                .paths
                .len(),
            2
        );
        let picked = suggested(&files, Kind::Model, None);
        assert_eq!(picked.len(), 2);
        assert!(picked.iter().all(|p| p.starts_with("a-Q4_K_M")));
    }

    #[test]
    fn weights_choose_one_format_and_datasets_remain_complete() {
        let files = vec![
            file("model.safetensors"),
            file("pytorch_model.bin"),
            file("config.json"),
            file(".gitattributes"),
        ];
        assert_eq!(suggested(&files, Kind::Model, None).len(), 2);
        assert_eq!(suggested(&files, Kind::Dataset, None).len(), 3);
        assert_eq!(suggested(&files, Kind::Model, Some("config.json")).len(), 1);
    }

    #[test]
    fn metadata_uses_lfs_sha256_and_pins_revision() {
        let data = serde_json::json!({"sha":"ab".repeat(20), "gated":"auto", "siblings":[
            {"rfilename":"weights.gguf","size":99,"lfs":{"sha256":"ab".repeat(32),"size":100}},
            {"rfilename":"config.json","blobId":"cd".repeat(20),"size":12}
        ]});
        let r = decode_repo(
            RepoRef::parse("owner/model", Kind::Model, DEFAULT_ENDPOINT).unwrap(),
            data,
        )
        .unwrap();
        assert!(r.gated);
        assert_eq!(r.files[0].size, Some(12));
        assert!(r.files[0].sha256.is_none());
        assert_eq!(
            r.files[1].sha256.as_ref().unwrap().algo,
            sdl_engine::verify::Algo::Sha256
        );
        assert_eq!(r.files[1].size, Some(100));
        assert_eq!(r.reference.revision, "ab".repeat(20));
    }

    #[test]
    fn encoded_revisions_and_filenames_round_trip_without_becoming_paths() {
        let r = RepoRef::parse(
            "https://huggingface.co/owner/model/tree/refs%2Fpr%2F1/Q4_K_M",
            Kind::Model,
            DEFAULT_ENDPOINT,
        )
        .unwrap();
        assert_eq!(r.revision, "refs/pr/1");
        assert_eq!(r.path.as_deref(), Some("Q4_K_M"));
        let url = r.file_url(MIRROR_ENDPOINT, "Q4_K_M/model #1.gguf").unwrap();
        assert_eq!(url.host_str(), Some("hf-mirror.com"));
        assert!(url.path().contains("refs%2Fpr%2F1"));
        assert!(url.path().contains("model%20%231.gguf"));
        for link in [
            "https://huggingface.co/o/m/tree/main/%2e%2e/file",
            "https://huggingface.co/o/m/tree/main/%5cfile",
            "https://huggingface.co/o/m/../other",
        ] {
            assert!(RepoRef::parse(link, Kind::Model, DEFAULT_ENDPOINT).is_err());
        }
    }

    #[test]
    fn lm_studio_and_dataset_layouts_are_separate() {
        let root = tempfile::tempdir().unwrap();
        let r = RepoRef::parse("owner/model", Kind::Model, DEFAULT_ENDPOINT).unwrap();
        assert_eq!(
            destination(root.path(), &r, "Q4/model.gguf", true).unwrap(),
            root.path().join("owner/model/model.gguf")
        );
        assert_eq!(
            destination(root.path(), &r, "Q4/model.gguf", false).unwrap(),
            root.path().join("owner/model/Q4/model.gguf")
        );
        let r = RepoRef::parse("owner/data", Kind::Dataset, DEFAULT_ENDPOINT).unwrap();
        assert_eq!(
            destination(root.path(), &r, "data/part.parquet", false).unwrap(),
            root.path().join("datasets/owner/data/data/part.parquet")
        );
        assert!(destination(root.path(), &r, "model.gguf", true).is_err());
    }

    #[test]
    fn unsafe_metadata_is_rejected_instead_of_partially_queued() {
        let reference = RepoRef::parse("o/m", Kind::Model, DEFAULT_ENDPOINT).unwrap();
        for siblings in [
            serde_json::json!([{"rfilename":"../escape"}]),
            serde_json::json!([{"rfilename":"A.gguf"},{"rfilename":"a.gguf"}]),
            serde_json::json!([{"rfilename":"model.gguf","lfs":{"sha256":"not-a-hash"}}]),
        ] {
            assert!(
                decode_repo(
                    reference.clone(),
                    serde_json::json!({"sha":"ab".repeat(20),"siblings":siblings})
                )
                .is_err()
            );
        }
        assert!(authorization("secret\r\nX-Leak: yes").is_err());
        let headers = authorization("hf_fixture").unwrap();
        assert!(headers.get(AUTHORIZATION).unwrap().is_sensitive());
    }

    async fn serve_response(response: String) -> (Url, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://{}/api/models/o/m",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
                assert!(request.len() < 16384);
            }
            stream.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, server)
    }

    #[tokio::test]
    async fn metadata_transport_is_bounded_and_never_follows_login_redirects() {
        let opts = sdl_engine::Options {
            proxy: sdl_engine::Proxy::None,
            ..Default::default()
        };
        let body = r#"{"sha":"fixture"}"#;
        let (url, server) = serve_response(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        assert_eq!(
            json(url, "hf_fixture", &opts).await.unwrap()["sha"],
            "fixture"
        );
        assert!(
            server
                .await
                .unwrap()
                .to_ascii_lowercase()
                .contains("authorization: bearer hf_fixture")
        );
        for (index, response) in [
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
            "HTTP/1.1 200 OK\r\nContent-Length: 33554433\r\nConnection: close\r\n\r\n".to_owned(),
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        ].into_iter().enumerate() {
            let (url, server) = serve_response(response).await;
            let error = json(url, "hf_fixture", &opts).await.unwrap_err();
            match index {
                0 => assert!(error.contains("302"), "Redirect was not returned to the caller: {error}"),
                1 => assert_eq!(error, crate::i18n::t("The Hub response is too large.")),
                _ => assert_eq!(error, crate::i18n::t("Access denied. Supply a read token and accept the repository's access terms on Hugging Face.")),
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "Live Hub smoke test; fetches only a small public configuration, never model weights"]
    async fn live_public_search_inspection_and_small_download() {
        let opts = sdl_engine::Options {
            proxy: sdl_engine::Proxy::None,
            ..Default::default()
        };
        let models = search(DEFAULT_ENDPOINT, Kind::Model, "Qwen3-0.6B", "", &opts)
            .await
            .unwrap();
        assert!(models.iter().any(|m| m.id == "Qwen/Qwen3-0.6B"));
        assert!(
            !search(DEFAULT_ENDPOINT, Kind::Dataset, "lhoestq/demo1", "", &opts)
                .await
                .unwrap()
                .is_empty()
        );
        let repo = repository(
            DEFAULT_ENDPOINT,
            RepoRef::parse("Qwen/Qwen3-0.6B", Kind::Model, DEFAULT_ENDPOINT).unwrap(),
            "",
            &opts,
        )
        .await
        .unwrap();
        let config = repo.files.iter().find(|f| f.path == "config.json").unwrap();
        assert!(config.size.is_some_and(|size| size < 16_384));
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("config.json");
        let download = sdl_engine::Download::start(
            sdl_engine::Request {
                url: repo
                    .reference
                    .file_url(DEFAULT_ENDPOINT, &config.path)
                    .unwrap(),
                headers: Default::default(),
                dest: sdl_engine::Destination::File(output.clone()),
            },
            sdl_engine::Options {
                checksum: config.sha256.clone(),
                ..opts
            },
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(45), download.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.size, config.size.unwrap());
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
        assert_eq!(json["model_type"], "qwen3");
    }
}
