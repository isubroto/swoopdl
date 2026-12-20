use reqwest::header::{HeaderName, HeaderValue};
use url::Url;

use crate::dialogs::Outcome;
use crate::{
    i18n::{mark, t},
    winui,
};

type Import = (Url, sdl_ipc::Command);

const SYNTAX: &str = mark("Paste one complete cURL command.");
const METHOD: &str = mark("cURL import supports HTTP and HTTPS GET requests.");
const OPTION: &str = mark("This cURL command uses an unsupported option.");
const HEADER: &str = mark("This cURL command includes an unsupported or invalid header.");

fn parse(command: &str) -> Result<Import, &'static str> {
    let words = words(command)?;
    let mut args = words.iter().map(String::as_str);
    if !matches!(args.next(), Some("curl" | "curl.exe")) {
        return Err(SYNTAX);
    }

    let mut url = None;
    let mut headers = Vec::new();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            set_url(&mut url, arg)?;
            continue;
        }
        let (flag, inline) = if arg.starts_with("--") {
            arg.split_once('=')
                .map_or((arg, None), |(a, b)| (a, Some(b)))
        } else if arg.len() > 2
            && matches!(arg.as_bytes()[1], b'H' | b'b' | b'A' | b'e' | b'X' | b'o')
        {
            (&arg[..2], Some(&arg[2..]))
        } else {
            (arg, None)
        };
        let mut value = || inline.or_else(|| args.next()).ok_or(SYNTAX);
        match flag {
            "--" => {
                set_url(&mut url, value()?)?;
                if args.next().is_some() {
                    return Err(SYNTAX);
                }
            }
            "--url" => set_url(&mut url, value()?)?,
            "-H" | "--header" => {
                let (name, value) = value()?.split_once(':').ok_or(HEADER)?;
                add_header(&mut headers, name, value)?;
            }
            "-b" | "--cookie" => {
                let value = value()?;
                if !value.contains('=') {
                    return Err(OPTION);
                }
                add_header(&mut headers, "cookie", value)?;
            }
            "-A" | "--user-agent" => add_header(&mut headers, "user-agent", value()?)?,
            "-e" | "--referer" => add_header(&mut headers, "referer", value()?)?,
            "-X" | "--request" if value()? == "GET" => {}
            "-X" | "--request" => return Err(METHOD),
            // Swoopdl's Save As dialog chooses the destination.
            "-o" | "--output" => {
                value()?;
            }
            "--proto" | "--proto-redir" if value()? == "=http,https" => {}
            "--compressed" | "-L" | "--location" | "-q" | "--disable" | "-g" | "--globoff"
            | "-f" | "--fail" | "-O" | "--remote-name" | "-G" | "--get"
                if inline.is_none() => {}
            _ => return Err(OPTION),
        }
    }

    let url = url.ok_or(SYNTAX)?;
    let request = sdl_ipc::Command {
        curl_headers: Some(headers),
        ..Default::default()
    };
    Ok((url, request))
}

fn set_url(url: &mut Option<Url>, value: &str) -> Result<(), &'static str> {
    if url.is_some() || value.chars().any(char::is_control) {
        return Err(SYNTAX);
    }
    let parsed = Url::parse(value).map_err(|_| METHOD)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(METHOD);
    }
    *url = Some(parsed);
    Ok(())
}

pub(crate) fn add_header(
    headers: &mut Vec<(String, String)>,
    name: &str,
    value: &str,
) -> Result<(), &'static str> {
    let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| HEADER)?;
    let value = value.trim_matches([' ', '\t']);
    HeaderValue::from_str(value).map_err(|_| HEADER)?;
    match name.as_str() {
        // The engine manages content encoding and connections.
        "accept-encoding" | "connection" | "te" => return Ok(()),
        "accept"
        | "accept-language"
        | "authorization"
        | "cache-control"
        | "content-type"
        | "cookie"
        | "dnt"
        | "origin"
        | "pragma"
        | "priority"
        | "referer"
        | "sec-gpc"
        | "upgrade-insecure-requests"
        | "user-agent" => {}
        n if n.starts_with("sec-ch-ua") || n.starts_with("sec-fetch-") => {}
        _ => return Err(HEADER),
    }
    if value.is_empty() || headers.iter().any(|(key, _)| key == name.as_str()) {
        return Err(HEADER);
    }
    headers.push((name.to_string(), value.to_owned()));
    Ok(())
}

fn words(command: &str) -> Result<Vec<String>, &'static str> {
    let command = command.trim().replace("\r\n", "\n");
    // Chromium's Windows variant caret-escapes the command line before CRT argument parsing.
    let windows = command.contains(" ^\"") || command.contains("^\n");
    let decoded = if windows {
        let mut chars = command.chars();
        let mut decoded = String::new();
        while let Some(ch) = chars.next() {
            if ch == '^' {
                let escaped = chars.next().ok_or(SYNTAX)?;
                if escaped != '\n' {
                    decoded.push(escaped);
                }
            } else {
                decoded.push(ch);
            }
        }
        decoded
    } else {
        command
    };

    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote = None;
    let mut chars = decoded.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some('"'), '"') if windows && chars.next_if_eq(&'"').is_some() => word.push('"'),
            (Some(q), ch) if q != '$' && q == ch => quote = None,
            (Some('$'), '\'') => quote = None,
            (Some('$'), '\\') => word.push(ansi_escape(&mut chars)?),
            (Some('"'), '\\') if windows && chars.next_if_eq(&'\\').is_some() => word.push('\\'),
            (Some('"'), '\\') if !windows => {
                if let Some(escaped) =
                    chars.next_if(|ch| matches!(ch, '"' | '\\' | '$' | '\x60' | '\n'))
                {
                    if escaped != '\n' {
                        word.push(escaped);
                    }
                } else {
                    word.push('\\');
                }
            }
            (Some('"'), '$' | '\x60') if !windows => return Err(SYNTAX),
            (Some(_), ch) => word.push(ch),
            (None, '\\') if !windows => {
                let escaped = chars.next().ok_or(SYNTAX)?;
                if escaped != '\n' {
                    started = true;
                    word.push(escaped);
                }
            }
            (None, '$') if !windows && chars.next_if_eq(&'\'').is_some() => {
                started = true;
                quote = Some('$');
            }
            (None, '"') | (None, '\'') if !windows || ch == '"' => {
                started = true;
                quote = Some(ch);
            }
            (None, ' ' | '\t') => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, '\n' | '\r' | ';' | '&' | '|' | '<' | '>' | '$' | '\x60' | '(' | ')') => {
                return Err(SYNTAX);
            }
            (None, ch) => {
                started = true;
                word.push(ch);
            }
        }
    }
    if quote.is_some() {
        return Err(SYNTAX);
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn ansi_escape(chars: &mut impl Iterator<Item = char>) -> Result<char, &'static str> {
    match chars.next() {
        Some('n') => Ok('\n'),
        Some('r') => Ok('\r'),
        Some('t') => Ok('\t'),
        Some(ch @ ('\\' | '\'' | '"')) => Ok(ch),
        Some('u') => {
            let code = (0..4).try_fold(0, |value, _| {
                chars.next()?.to_digit(16).map(|digit| value * 16 + digit)
            });
            code.and_then(char::from_u32).ok_or(SYNTAX)
        }
        _ => Err(SYNTAX),
    }
}

pub fn apply_headers(context: &sdl_ipc::Command, target: &mut reqwest::header::HeaderMap) {
    for (name, value) in context.curl_headers.iter().flatten() {
        if let (Ok(name), Ok(mut value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            if matches!(name.as_str(), "authorization" | "cookie") {
                value.set_sensitive(true);
            }
            target.insert(name, value);
        }
    }
}

pub fn can_export(item: &crate::model::Item) -> bool {
    matches!(item.url.scheme(), "http" | "https")
        && item.url.username().is_empty()
        && item.url.password().is_none()
        && item.context.post.is_none()
        && item.video.is_none()
        && item.gallery.is_none()
        && item.zip_pick.is_none()
        && item.torrent.is_none()
        && item.remote.is_none()
        && item.site.is_none()
        && item.huggingface.is_none()
}

pub fn export(url: &Url, filename: &str, headers: &reqwest::header::HeaderMap) -> String {
    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    let mut command = format!(
        "curl --disable --globoff --location --fail --proto '=http,https' --proto-redir '=http,https' --url {}",
        quote(url.as_str())
    );
    for (name, value) in headers {
        if let Ok(value) = std::str::from_utf8(value.as_bytes()) {
            command.push_str(" --header ");
            command.push_str(&quote(&format!("{name}: {value}")));
        }
    }
    command.push_str(" --output ");
    command.push_str(&quote(&format!("./{filename}")));
    command
}

#[derive(Default)]
pub struct Dialog {
    command: String,
    error: Option<&'static str>,
}

impl Dialog {
    pub fn from_clipboard() -> Self {
        let command = crate::clipboard_text()
            .filter(|clip| matches!(clip.split_whitespace().next(), Some("curl" | "curl.exe")))
            .unwrap_or_default();
        Self {
            command,
            error: None,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome<Import> {
        crate::dialogs::window(
            ctx,
            "import-curl",
            "Import cURL",
            [568.0, 248.0],
            false,
            winui::LIGHT_BG(),
            |ui, origin| {
                let at = |x, y| origin + egui::vec2(x, y);
                let rect = |x, y, w, h| egui::Rect::from_min_size(at(x, y), egui::vec2(w, h));
                winui::text(
                    ui.painter(),
                    at(16.0, 26.0).x,
                    at(16.0, 26.0).y,
                    t("Paste a command from your browser's Copy as cURL menu."),
                    winui::LIGHT_TEXT(),
                );
                let input = winui::multiline_light(
                    ui,
                    rect(16.0, 38.0, 536.0, 136.0),
                    &mut self.command,
                    "curl-command",
                    true,
                );
                if input.changed() {
                    self.error = None;
                }
                if ui.memory(|m| m.focused().is_none()) {
                    input.request_focus();
                }
                if let Some(error) = self.error {
                    winui::text(
                        ui.painter(),
                        at(16.0, 195.0).x,
                        at(16.0, 195.0).y,
                        t(error),
                        winui::LIGHT_TEXT(),
                    );
                }
                if winui::button_light(
                    ui,
                    rect(384.0, 211.0, 80.0, 23.0),
                    "Import",
                    if self.command.trim().is_empty() {
                        winui::ButtonKind::Disabled
                    } else {
                        winui::ButtonKind::Default
                    },
                    false,
                )
                .clicked()
                {
                    match parse(&self.command) {
                        Ok(import) => return Outcome::Done(import),
                        Err(error) => self.error = Some(error),
                    }
                }
                if winui::button_light(
                    ui,
                    rect(472.0, 211.0, 80.0, 23.0),
                    "Cancel",
                    winui::ButtonKind::Normal,
                    false,
                )
                .clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    return Outcome::Closed;
                }
                Outcome::Open
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_browser_get_in_bash_and_windows_cmd_formats() {
        let bash = "curl $'https://example.test/it\\'s.zip?x=1&y=2' \\\n  -H 'Authorization: Bearer example' -b 'sid=abc' --compressed";
        let cmd = "curl ^\"https://example.test/a%20b.zip?x=1^&y=2^\" ^\r\n  -H ^\"sec-ch-ua: ^\"^\"Chromium^\"^\"^\" -b ^\"sid=abc^\"";
        let (url, request) = parse(bash).unwrap();
        assert_eq!(url.as_str(), "https://example.test/it's.zip?x=1&y=2");
        assert_eq!(
            request.curl_headers.unwrap(),
            [
                ("authorization".into(), "Bearer example".into()),
                ("cookie".into(), "sid=abc".into())
            ]
        );
        let (url, request) = parse(cmd).unwrap();
        assert_eq!(url.as_str(), "https://example.test/a%20b.zip?x=1&y=2");
        assert_eq!(
            request.curl_headers.unwrap()[0],
            ("sec-ch-ua".into(), "\"Chromium\"".into())
        );
        let firefox = "curl 'https://example.test/a.zip' --compressed -H 'TE: trailers' -H 'Accept-Encoding: gzip, deflate, br' -H 'Cookie: sid=abc'";
        assert_eq!(
            parse(firefox).unwrap().1.curl_headers.unwrap(),
            [("cookie".into(), "sid=abc".into())]
        );
    }

    #[test]
    fn rejects_commands_that_cannot_be_reproduced_as_one_get() {
        for command in [
            "curl https://example.test --data-raw 'x=1'",
            "curl https://example.test --request POST",
            "curl https://example.test --cookie cookies.txt",
            "curl https://example.test -H @headers.txt",
            "curl https://example.test -H 'X-API-Key: secret'",
            "curl https://example.test; curl https://example.test/second",
            "curl https://example.test https://example.test/second",
            "curl 'file:///private/file'",
        ] {
            assert!(parse(command).is_err(), "{command}");
        }
    }

    #[test]
    fn exported_command_round_trips_url_and_headers() {
        let url = Url::parse("https://example.test/it's.zip?name=[one]&next=%24").unwrap();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::COOKIE,
            HeaderValue::from_static("sid=it's-$literal"),
        );
        let command = export(&url, "it's.zip", &headers);
        assert!(command.ends_with(" --output './it'\\''s.zip'"));
        let (parsed, request) = parse(&command).unwrap();
        let mut actual = reqwest::header::HeaderMap::new();
        apply_headers(&request, &mut actual);
        assert_eq!(parsed, url);
        assert_eq!(actual, headers);
        assert!(actual[reqwest::header::COOKIE].is_sensitive());
        assert!(!serde_json::to_string(&request).unwrap().contains("sid="));
    }
}
