use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use roxmltree::{Document, Node, ParsingOptions};
use sdl_engine::verify::{Algo, Hash};
use url::Url;

use super::Imported;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const V4: &str = "urn:ietf:params:xml:ns:metalink";
const V3: &str = "http://www.metalinker.org/";

#[derive(Clone, Debug, PartialEq)]
pub struct Metalink {
    pub name: String,
    pub size: Option<u64>,
    pub checksum: Option<Hash>,
    pub mirrors: Vec<Url>,
}

pub fn read_metalink(path: &Path) -> Result<Vec<Imported>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    import_metalink(text)
}

pub fn import_metalink(text: &str) -> Result<Vec<Imported>, String> {
    if text.len() > MAX_BYTES {
        return Err(crate::i18n::t("Metalink files must be at most 4 MiB.").into());
    }
    let doc = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
        },
    )
    .map_err(|error| error.to_string())?;
    let root = doc.root_element();
    let namespace = root.tag_name().namespace();
    if root.tag_name().name() != "metalink" || !matches!(namespace, Some(V3 | V4) | None) {
        return Err(crate::i18n::t("Expected a Metalink document.").into());
    }
    let legacy_files = child(root, "files");
    let legacy = namespace == Some(V3) || (namespace.is_none() && legacy_files.is_some());
    let files = if legacy {
        legacy_files
            .into_iter()
            .flat_map(|node| children(node, "file"))
            .collect()
    } else {
        children(root, "file").collect::<Vec<_>>()
    };
    Ok(files
        .into_iter()
        .filter_map(|file| entry(file, legacy))
        .collect())
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && child.tag_name().namespace() == node.tag_name().namespace()
    })
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &'static str) -> Option<Node<'a, 'input>> {
    children(node, name).next()
}

fn entry(file: Node<'_, '_>, legacy: bool) -> Option<Imported> {
    let raw_name = file.attribute("name")?.trim();
    if raw_name.is_empty() || matches!(raw_name, "." | "..") || raw_name.contains(['/', '\\', ':'])
    {
        return None;
    }
    let name = sdl_engine::naming::sanitize(raw_name);
    let size = child(file, "size").and_then(|node| node.text()?.trim().parse().ok());
    let hashes = if legacy {
        child(file, "verification")
    } else {
        Some(file)
    };
    let mut checksums = Vec::new();
    for node in hashes.into_iter().flat_map(|node| children(node, "hash")) {
        let algorithm = node.attribute("type").unwrap_or_default().trim();
        let normalized = algorithm.to_ascii_lowercase().replace('-', "");
        if matches!(
            normalized.as_str(),
            "crc32" | "md5" | "sha1" | "sha256" | "sha512"
        ) {
            let value = node.text()?.trim();
            if !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            checksums.push(Hash::parse(&format!("{normalized}:{value}"))?);
        }
    }
    let checksum = checksums.into_iter().max_by_key(|hash| match hash.algo {
        Algo::Crc32 => 0,
        Algo::Md5 => 1,
        Algo::Sha1 => 2,
        Algo::Sha256 => 3,
        Algo::Sha512 => 4,
    });
    let resources = if legacy {
        child(file, "resources")?
    } else {
        file
    };
    let mut urls: Vec<_> = children(resources, "url")
        .filter_map(|node| {
            let url = Url::parse(node.text()?.trim()).ok()?;
            if !sdl_engine::download::is_mirror_url(&url) {
                return None;
            }
            let rank = if legacy {
                let preference = node
                    .attribute("preference")
                    .and_then(|v| v.parse::<u32>().ok());
                100 - preference.filter(|v| (1..=100).contains(v)).unwrap_or(1)
            } else {
                node.attribute("priority")
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|v| (1..=999_999).contains(v))
                    .unwrap_or(999_999)
            };
            Some((rank, url))
        })
        .collect();
    urls.sort_by_key(|(rank, _)| *rank);
    let mut urls = urls.into_iter().map(|(_, url)| url);
    let primary = urls.next()?;
    let mut seen = HashSet::from([primary.clone()]);
    let mirrors = urls
        .filter(|url| {
            (primary.scheme() != "https" || url.scheme() == "https") && seen.insert(url.clone())
        })
        .collect();
    Some(Imported {
        url: primary.into(),
        metalink: Some(Metalink {
            name,
            size,
            checksum,
            mirrors,
        }),
        ..Default::default()
    })
}
