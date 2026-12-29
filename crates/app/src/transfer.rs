//! Tasks → Export / Import (D-021): the list's addresses to a text file or an IDM export file
//! (`.ef2`), and downloads from either. IDM's import finds every web address in a file and shows
//! them to check before they are added; so does ours (in Link grabber, grabber.rs). An `.ef2` file holds one block per
//! download — `<`, the address, `referer: …` / `cookie: …` / `User-Agent: …` lines, `>` — so a
//! list moves between IDM and SDL with its request context.

use crate::model::Item;
mod metalink;
pub use metalink::{Metalink, read_metalink};

/// A download read from a file: its address and what the browser sent with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub url: String,
    pub referer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    /// From a private window's page: kept out of the saved list.
    pub private: bool,
    pub metalink: Option<Metalink>,
    /// Links from one post share this allocation even when another post has the same title.
    pub package: Option<std::sync::Arc<str>>,
    pub password: Option<String>,
    pub from_page: bool,
}

/// One address per line.
pub fn export_text(items: &[Item]) -> String {
    items.iter().map(|i| format!("{}\r\n", i.url)).collect()
}

/// IDM's export format.
pub fn export_ef2(items: &[Item]) -> String {
    let mut out = String::new();
    for i in items {
        out.push_str("<\r\n");
        out.push_str(&format!("{}\r\n", i.url));
        let c = &i.context;
        if let Some(r) = c.referer.as_deref().filter(|r| !r.is_empty()) {
            out.push_str(&format!("referer: {r}\r\n"));
        }
        if let Some(k) = c.cookies.as_deref().filter(|k| !k.is_empty()) {
            out.push_str(&format!("cookie: {k}\r\n"));
        }
        if let Some(u) = c.user_agent.as_deref().filter(|u| !u.is_empty()) {
            out.push_str(&format!("User-Agent: {u}\r\n"));
        }
        out.push_str(">\r\n");
    }
    out
}

/// The downloads in a file: `.ef2` blocks when it has them, else every HTTP, FTP, and eD2k
/// address in the text (each once, in order).
pub fn import(text: &str) -> Vec<Imported> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let blocks = ef2_blocks(text);
    if !blocks.is_empty() {
        return blocks;
    }
    let mut seen = std::collections::HashSet::new();
    addresses(text)
        .into_iter()
        .filter(|u| seen.insert(u.clone()))
        .map(|url| Imported {
            url,
            ..Default::default()
        })
        .collect()
}

fn ef2_blocks(text: &str) -> Vec<Imported> {
    let mut out = Vec::new();
    let mut cur: Option<Imported> = None;
    for line in text.lines().map(str::trim) {
        match line {
            "<" => cur = Some(Imported::default()),
            ">" => {
                if let Some(d) = cur.take().filter(|d| downloadable(&d.url)) {
                    out.push(d);
                }
            }
            _ => {
                let Some(d) = cur.as_mut() else { continue };
                if d.url.is_empty() {
                    d.url = line.to_owned();
                } else if let Some((k, v)) = line.split_once(':') {
                    let v = v.trim().to_owned();
                    match k.trim().to_ascii_lowercase().as_str() {
                        "referer" => d.referer = Some(v),
                        "cookie" => d.cookies = Some(v),
                        "user-agent" => d.user_agent = Some(v),
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

fn downloadable(url: &str) -> bool {
    sdl_engine::parse_url(url).is_ok_and(|u| sdl_engine::supported(&u))
}

/// Every download address in free text (a page saved as text, a list, a mail).
fn addresses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rel) = text[at..].find("://") {
        let sep = at + rel;
        // Find the scheme right before "://", including the digit in ed2k.
        let start = text[..sep]
            .char_indices()
            .rev()
            .find(|(_, c)| !c.is_ascii_alphanumeric())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let rest = &text[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .unwrap_or(rest.len());
        let cand = rest[..end].trim_end_matches(['.', ',', ';', ')', ']', '}']);
        if downloadable(cand) {
            out.push(cand.to_owned());
        }
        at = (start + end).max(sep + 3);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::metalink::import_metalink;
    use super::*;

    #[test]
    fn metalink_import_orders_sources_and_keeps_whole_file_checksums() {
        let sha256 = "ab".repeat(32);
        let xml = format!(
            r#"<m:metalink xmlns:m="urn:ietf:params:xml:ns:metalink">
            <m:file name="release &amp; notes.zip">
              <m:size>42</m:size>
              <m:hash type="sha-256">{sha256}</m:hash>
              <m:pieces type="sha-512" length="42"><m:hash>{}</m:hash></m:pieces>
              <m:url priority="9">https://b.test/file</m:url>
              <m:url priority="1">https://a.test/file?x=1&amp;y=2</m:url>
              <m:url priority="3">https://b.test/file</m:url>
            </m:file>
            <m:file name="../escape"><m:url>https://a.test/escape</m:url></m:file>
          </m:metalink>"#,
            "cd".repeat(64)
        );
        let rows = import_metalink(&xml).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://a.test/file?x=1&y=2");
        let meta = rows[0].metalink.as_ref().unwrap();
        assert_eq!(meta.name, "release & notes.zip");
        assert_eq!(meta.size, Some(42));
        assert_eq!(meta.mirrors[0].as_str(), "https://b.test/file");
        assert_eq!(meta.mirrors.len(), 1);
        assert_eq!(meta.checksum, sdl_engine::verify::Hash::parse(&sha256));
    }

    #[test]
    fn legacy_metalink_uses_preferences_and_rejects_dtds() {
        let xml = r#"<metalink xmlns="http://www.metalinker.org/"><files>
          <file name="file.zip"><verification><hash type="md5">aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</hash></verification>
            <resources><url preference="10">https://backup.test/file</url>
            <url preference="100">https://primary.test/file</url>
            <url preference="80">http://insecure.test/file</url></resources>
          </file>
        </files></metalink>"#;
        let rows = import_metalink(xml).unwrap();
        assert_eq!(rows[0].url, "https://primary.test/file");
        let meta = rows[0].metalink.as_ref().unwrap();
        assert_eq!(meta.mirrors.len(), 1);
        assert_eq!(meta.mirrors[0].as_str(), "https://backup.test/file");
        assert!(meta.checksum.is_some());
        assert!(import_metalink(r#"<!DOCTYPE metalink [<!ENTITY x "test">]><metalink/>"#).is_err());
        assert!(import_metalink("<html>https://a.test/file</html>").is_err());
    }

    #[test]
    fn idm_export_files_round_trip() {
        let mut a = Item::new(
            1,
            "https://x.org/a.zip".parse().unwrap(),
            "C:\\d\\a.zip".into(),
            crate::model::Category::Compressed,
        );
        a.context.referer = Some("https://x.org/".into());
        a.context.cookies = Some("sid=1".into());
        let b = Item::new(
            2,
            "https://y.org/b.iso".parse().unwrap(),
            "C:\\d\\b.iso".into(),
            crate::model::Category::General,
        );
        let text = export_ef2(&[a, b]);
        assert_eq!(
            import(&text),
            vec![
                Imported {
                    from_page: false,
                    package: None,
                    password: None,
                    url: "https://x.org/a.zip".into(),
                    referer: Some("https://x.org/".into()),
                    cookies: Some("sid=1".into()),
                    user_agent: None,
                    private: false,
                    metalink: None,
                },
                Imported {
                    url: "https://y.org/b.iso".into(),
                    ..Default::default()
                },
            ]
        );
    }

    #[test]
    fn addresses_are_found_in_any_text() {
        let text = "See https://a.org/x.zip, and (http://b.org/y.rar). Again: https://a.org/x.zip\n\
                    <a href=\"https://c.org/z.7z\">z</a> ftp://f.org/f mailto://x httpnot";
        let urls: Vec<String> = import(text).into_iter().map(|d| d.url).collect();
        assert_eq!(
            urls,
            [
                "https://a.org/x.zip",
                "http://b.org/y.rar",
                "https://c.org/z.7z",
                "ftp://f.org/f"
            ]
        );
        assert_eq!(export_text(&[]), "");
    }
}
