//! Explicit local Spotify credentials. Cache files hold only a random keychain reference.
use super::Accounts;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sdl_music::spotify::Access;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use url::Url;

#[derive(clap::Args)]
pub(super) struct Args {
    #[arg(long, global = true)]
    use_official_api: bool,
    #[arg(
        long,
        global = true,
        requires = "client_id",
        conflicts_with = "auth_token"
    )]
    user_auth: bool,
    #[arg(long, global = true)]
    client_id: Option<String>,
    #[arg(
        long,
        global = true,
        requires = "client_id",
        conflicts_with = "auth_token"
    )]
    client_secret: Option<String>,
    #[arg(long, global = true)]
    auth_token: Option<String>,
    #[arg(long, global = true)]
    headless: bool,
    #[arg(long, global = true, conflicts_with = "no_cache")]
    cache_path: Option<PathBuf>,
    #[arg(long, global = true)]
    no_cache: bool,
    #[arg(long, global = true, conflicts_with = "no_cache")]
    use_cache_file: bool,
    #[arg(long,global=true,default_value_t=2,value_parser=clap::value_parser!(u32).range(0..=20))]
    max_retries: u32,
    #[arg(long,global=true,value_parser=["album","single","compilation"])]
    album_type: Option<String>,
    #[arg(long, global = true)]
    fetch_albums: bool,
    #[arg(long,global=true,value_delimiter=',',num_args=1..)]
    ignore_albums: Vec<String>,
    #[arg(long, global = true)]
    playlist_numbering: bool,
    #[arg(long, global = true)]
    playlist_retain_track_cover: bool,
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot create Spotify login state"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn profile(path: &std::path::Path) -> Result<String> {
    use std::{
        fs::File,
        io::{Read, Write},
    };
    match File::create_new(path) {
        Ok(mut file) => {
            let id = random()?;
            file.write_all(id.as_bytes())?;
            Ok(id)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut id = String::new();
            File::open(path)?.take(44).read_to_string(&mut id)?;
            ensure!(
                id.len() == 43 && URL_SAFE_NO_PAD.decode(&id).is_ok(),
                "Expected a Swoopdl Spotify cache reference"
            );
            Ok(id)
        }
        Err(e) => Err(e.into()),
    }
}

impl Args {
    pub async fn access(self, accounts: Option<&dyn Accounts>) -> Result<Access> {
        let mut access = Access {
            retries: self.max_retries as usize,
            playlist_numbering: self.playlist_numbering,
            playlist_retain_track_cover: self.playlist_retain_track_cover,
            album_type: self.album_type,
            ignore_albums: self.ignore_albums,
            fetch_albums: self.fetch_albums,
            ..Default::default()
        };
        let path = self
            .cache_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(".swoopdl-spotify"));
        if self.use_cache_file {
            let mut dir = path.as_os_str().to_owned();
            dir.push(".tracks");
            access.track_cache = Some(dir.into());
        }
        let cache = !self.no_cache && (self.use_cache_file || self.cache_path.is_some());
        let has_credentials = self.client_id.is_some() || self.auth_token.is_some();
        if !has_credentials && (!cache || (!self.use_official_api && access.token.is_none())) {
            ensure!(
                !self.use_official_api || access.token.is_some(),
                "Official Spotify access requires --auth-token, SDL_SPOTIFY_TOKEN or a client ID and secret"
            );
            return Ok(access);
        }
        let id = self.client_id.as_deref().unwrap_or_default();
        let mode = if self.user_auth {
            "refresh"
        } else if self.auth_token.is_some() || id.is_empty() {
            "token"
        } else {
            "client"
        };
        let store = if cache {
            let store = accounts.context("Spotify caching requires the app keychain")?;
            let key = format!(
                "{}-{mode}-{}",
                profile(&path)?,
                URL_SAFE_NO_PAD.encode(Sha256::digest(id.as_bytes()))
            );
            Some((store, key))
        } else {
            None
        };
        let supplied = if mode == "token" {
            self.auth_token.or(access.token.take())
        } else if self.user_auth {
            None
        } else {
            self.client_secret
        };
        let cached = if supplied.is_none()
            && let Some((store, key)) = &store
        {
            store.spotify_read(key)?
        } else {
            None
        };
        let secret = supplied.or(cached);
        let (token, persist) = if mode == "token" {
            let token = secret
                .filter(|s| !s.trim().is_empty())
                .context("Missing Spotify access token")?;
            (token.clone(), Some(token))
        } else {
            ensure!(!id.trim().is_empty(), "Missing Spotify client ID");
            let mut params = vec![("client_id", id.to_string())];
            if self.user_auth {
                if let Some(refresh) = secret.as_ref() {
                    params.extend([
                        ("grant_type", "refresh_token".into()),
                        ("refresh_token", refresh.clone()),
                    ]);
                } else {
                    let (code, verifier) = login(id, self.headless).await?;
                    params.extend([
                        ("grant_type", "authorization_code".into()),
                        ("redirect_uri", REDIRECT.into()),
                        ("code", code),
                        ("code_verifier", verifier),
                    ]);
                }
            } else {
                params.extend([
                    ("grant_type", "client_credentials".into()),
                    (
                        "client_secret",
                        secret
                            .clone()
                            .context("Supply --client-secret or select --user-auth")?,
                    ),
                ]);
            }
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params)
                .finish();
            let response = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .build()?
                .post("https://accounts.spotify.com/api/token")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await?;
            ensure!(
                response.status().is_success(),
                "Spotify authentication failed ({})",
                response.status()
            );
            let data: serde_json::Value = serde_json::from_slice(&response.bytes().await?)?;
            let token = data["access_token"]
                .as_str()
                .context("Missing Spotify token")?
                .to_owned();
            let persist = if self.user_auth {
                data["refresh_token"].as_str().map(str::to_owned).or(secret)
            } else {
                secret
            };
            (token, persist)
        };
        if let Some((store, key)) = store
            && let Some(secret) = persist
        {
            store.spotify_write(&key, &secret)?;
        }
        access.token = Some(token);
        Ok(access)
    }
}

const REDIRECT: &str = "http://127.0.0.1:8888/callback";
async fn login(id: &str, headless: bool) -> Result<(String, String)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8888").await?;
    let verifier = random()?;
    let state = random()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://accounts.spotify.com/authorize")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", id),
        ("response_type", "code"),
        ("redirect_uri", REDIRECT),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
        (
            "scope",
            "user-library-read playlist-read-private playlist-read-collaborative user-follow-read",
        ),
    ]);
    if headless || open::that(url.as_str()).is_err() {
        eprintln!("Open Spotify login in a browser on this computer\n{url}")
    }
    let code=tokio::time::timeout(Duration::from_secs(180),async{
loop{
let (mut socket,_)=listener.accept().await?;
let mut line=String::new();
let mut reader=tokio::io::BufReader::new((&mut socket).take(8192));
if !matches!(tokio::time::timeout(Duration::from_secs(3),reader.read_line(&mut line)).await,Ok(Ok(_))){continue}
let Some(target)=line.strip_prefix("GET ").and_then(|l|l.split_once(' ')).map(|p|p.0).filter(|p|p.starts_with("/callback?"))else{continue};
let callback=Url::parse(&format!("http://127.0.0.1:8888{target}"))?;
if !callback.query_pairs().any(|(k,v)|k=="state" && v==state){continue}
let _=socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/plain\r\n\r\nReturn to Swoopdl.").await;
return callback.query_pairs().find(|(k,_)|k=="code").map(|(_,v)|v.into_owned()).context("Spotify login declined")
}
}).await.context("Spotify login timed out")??;
    Ok((code, verifier))
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Cmd};
    use clap::Parser;
    #[tokio::test]
    async fn spotify_access_flags() {
        let Cmd::Music { spotify, .. } = Cli::try_parse_from([
            "sdl",
            "music",
            "url",
            "saved",
            "--auth-token",
            "test",
            "--use-official-api",
            "--no-cache",
            "--max-retries",
            "0",
            "--album-type",
            "album",
            "--fetch-albums",
            "--ignore-albums",
            "demo,bonus",
        ])
        .unwrap()
        .cmd
        else {
            panic!()
        };
        let access = spotify.access(None).await.unwrap();
        assert_eq!(access.token.as_deref(), Some("test"));
        assert_eq!(access.retries, 0);
        assert_eq!(access.ignore_albums, ["demo", "bonus"]);
        assert!(access.fetch_albums);
        assert!(
            Cli::try_parse_from([
                "sdl",
                "music",
                "url",
                "saved",
                "--no-cache",
                "--use-cache-file"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["sdl", "music", "url", "saved", "--user-auth"]).is_err());
    }
    #[test]
    fn cache_reference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache");
        let id = super::profile(&path).unwrap();
        assert_eq!(super::profile(&path).unwrap(), id);
        std::fs::write(&path, "unrelated").unwrap();
        assert!(super::profile(&path).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "unrelated");
    }
}
