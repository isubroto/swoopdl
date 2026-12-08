//! Submit a torrent to a running qBittorrent Web UI.

use std::time::Duration;

use qbit_rs::{Qbit, model::Credential};
use reqwest::{header, multipart};
use url::{Host, Url};

use crate::{MAX_TORRENT_FILE, Source, trackers};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Use an HTTPS Web UI address or HTTP on localhost.")]
    Address,
    #[error("Could not connect to the qBittorrent Web UI.")]
    Connection,
    #[error("qBittorrent login failed. Check the Web UI address and credentials.")]
    Login,
    #[error("qBittorrent rejected the torrent (HTTP {0}).")]
    Status(u16),
    #[error("qBittorrent did not accept the torrent.")]
    Rejected,
    #[error("Enter one magnet link or choose one .torrent file.")]
    Source,
}

pub fn endpoint(text: &str) -> Result<Url, Error> {
    let mut url = Url::parse(text.trim()).map_err(|_| Error::Address)?;
    let local = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(url.scheme() == "https" || url.scheme() == "http" && local)
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Address);
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| Error::Address)?
            .push("");
    }
    Ok(url)
}

pub async fn send(
    address: &str,
    username: String,
    password: String,
    source: Source,
    start: bool,
) -> Result<(), Error> {
    let endpoint = endpoint(address)?;
    let valid_source = match &source {
        Source::Magnet(uri) => !uri.contains(['\r', '\n']),
        Source::File(bytes) => {
            bytes.len() as u64 <= MAX_TORRENT_FILE && trackers::has_torrent_info(bytes)
        }
    };
    if !valid_source {
        return Err(Error::Source);
    }
    let origin = endpoint.origin().ascii_serialization();
    let headers = header::HeaderMap::from_iter([
        (
            header::ORIGIN,
            header::HeaderValue::from_str(&origin).map_err(|_| Error::Address)?,
        ),
        (
            header::REFERER,
            header::HeaderValue::from_str(endpoint.as_str()).map_err(|_| Error::Address)?,
        ),
    ]);
    let http = sdl_engine::tls::configure(reqwest::Client::builder())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .default_headers(headers)
        .build()
        .map_err(|_| Error::Connection)?;
    let client = Qbit::new_with_client(
        endpoint.clone(),
        Credential::new(username, password),
        http.clone(),
    );
    client.login(false).await.map_err(|_| Error::Login)?;
    let cookie = client.get_cookie().await.ok_or(Error::Login)?;
    let cookie = cookie
        .split(';')
        .next()
        .filter(|pair| pair.contains('='))
        .ok_or(Error::Login)?;
    let result = submit(&http, &endpoint, &cookie, source, start).await;
    // Best effort: expiry still limits the session if the server is unreachable.
    let _ = tokio::time::timeout(Duration::from_secs(1), client.logout()).await;
    result
}

async fn submit(
    http: &reqwest::Client,
    endpoint: &Url,
    cookie: &str,
    source: Source,
    start: bool,
) -> Result<(), Error> {
    let form = multipart::Form::new()
        .text("stopped", (!start).to_string())
        .text("paused", (!start).to_string());
    let form = match source {
        Source::Magnet(uri) => form.text("urls", uri),
        Source::File(bytes) => form.part(
            "torrents",
            multipart::Part::bytes(bytes)
                .file_name("download.torrent")
                .mime_str("application/x-bittorrent")
                .expect("constant MIME type"),
        ),
    };
    let url = endpoint
        .join("api/v2/torrents/add")
        .map_err(|_| Error::Address)?;
    let mut response = http
        .post(url)
        .header(header::COOKIE, cookie)
        .multipart(form)
        .send()
        .await
        .map_err(|_| Error::Connection)?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    // Older servers can send HTTP 200 with a failure body. qbit-rs's add method
    // discards that body, so read the protocol acknowledgement here.
    let mut answer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Connection)? {
        if answer.len() + chunk.len() > 4096 {
            return Err(Error::Rejected);
        }
        answer.extend_from_slice(&chunk);
    }
    if str::from_utf8(&answer).is_ok_and(|text| text.trim() == "Ok.")
        || serde_json::from_slice::<serde_json::Value>(&answer).is_ok_and(|json| {
            ["success_count", "pending_count"]
                .iter()
                .any(|key| json[key].as_u64().is_some_and(|count| count > 0))
        })
    {
        Ok(())
    } else {
        Err(Error::Rejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    const TORRENT: &[u8] = b"d4:infod4:name4:testee";

    #[tokio::test]
    async fn rejects_non_torrent_files_before_login() {
        let result = send(
            "http://127.0.0.1:8080",
            "user".into(),
            "example".into(),
            Source::File(b"unrelated file".to_vec()),
            false,
        )
        .await;
        assert!(matches!(result, Err(Error::Source)));
    }

    #[test]
    fn only_loopback_allows_http_and_a_reverse_proxy_prefix_stays_in_place() {
        for url in [
            "http://192.0.2.1:8080",
            "https://admin:password@example.test",
            "https://example.test/?token=secret",
            "file:///tmp/qbit",
        ] {
            assert!(endpoint(url).is_err(), "{url}");
        }
        for url in ["http://127.0.0.1:8080", "http://[::1]:8080"] {
            assert!(endpoint(url).is_ok(), "{url}");
        }
        let url = endpoint("https://example.test/qbit").unwrap();
        assert_eq!(
            url.join("api/v2/torrents/add").unwrap().as_str(),
            "https://example.test/qbit/api/v2/torrents/add"
        );
    }

    #[tokio::test]
    async fn hands_off_magnets_and_torrent_files_and_checks_both_acknowledgement_formats() {
        for (source, acknowledgement, start, accepted) in [
            (
                Source::Magnet(
                    "magnet:?xt=urn:btih:0123456789012345678901234567890123456789".into(),
                ),
                "Ok.",
                false,
                true,
            ),
            (
                Source::File(TORRENT.to_vec()),
                r#"{"success_count":1,"failure_count":0,"pending_count":0,"added_torrent_ids":["hash"]}"#,
                true,
                true,
            ),
            (Source::File(TORRENT.to_vec()), "Fails.", false, false),
            (
                Source::File(TORRENT.to_vec()),
                r#"{"success_count":0,"failure_count":1,"pending_count":0}"#,
                false,
                false,
            ),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}/qbit", server.local_addr().unwrap());
            let expected_source = source.clone();
            let server = tokio::spawn(async move {
                for path in ["auth/login", "torrents/add", "auth/logout"] {
                    let (stream, _) = server.accept().await.unwrap();
                    let mut stream = BufReader::new(stream);
                    let mut head = String::new();
                    loop {
                        assert!(stream.read_line(&mut head).await.unwrap() > 0);
                        if head.ends_with("\r\n\r\n") {
                            break;
                        }
                    }
                    assert!(
                        head.lines()
                            .next()
                            .unwrap()
                            .contains(&format!("/qbit/api/v2/{path} HTTP/1.1"))
                    );
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or_default();
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).await.unwrap();
                    let body = String::from_utf8_lossy(&body);
                    let (headers, response) = match path {
                        "auth/login" => {
                            assert!(
                                body.contains("username=user") && body.contains("password=example")
                            );
                            ("Set-Cookie: SID=test-session; HttpOnly; Path=/\r\n", "Ok.")
                        }
                        "torrents/add" => {
                            assert!(
                                head.to_ascii_lowercase()
                                    .contains("cookie: sid=test-session\r\n")
                            );
                            assert!(body.contains(&format!("name=\"stopped\"\r\n\r\n{}", !start)));
                            assert!(body.contains(&format!("name=\"paused\"\r\n\r\n{}", !start)));
                            match &expected_source {
                                Source::Magnet(magnet) => assert!(body.contains(magnet)),
                                Source::File(bytes) => {
                                    assert!(body.contains("filename=\"download.torrent\""));
                                    assert!(body.contains(str::from_utf8(bytes).unwrap()));
                                }
                            }
                            ("", acknowledgement)
                        }
                        _ => ("", ""),
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{response}",
                        response.len()
                    );
                    stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let result = send(&address, "user".into(), "example".into(), source, start).await;
            if accepted {
                assert!(result.is_ok(), "{result:?}");
            } else {
                assert!(matches!(result, Err(Error::Rejected)), "{result:?}");
            }
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}
