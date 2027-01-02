//! Narrow public surface shared by paired browsers and automation.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub const FORMATS: &[&str] = &["mp3", "flac", "wav", "m4a", "opus", "ogg"];
pub const RATES: &[&str] = &["96k", "128k", "160k", "192k", "256k", "320k"];

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Settings {},
    Progress {},
    Cancel {},
    Download {
        url: String,
        format: String,
        bitrate: String,
        providers: Vec<String>,
        #[serde(default)]
        skip_explicit: bool,
    },
}
impl Request {
    pub fn validate(&self) -> Result<()> {
        if let Self::Download {
            url,
            format,
            bitrate,
            providers,
            ..
        } = self
        {
            ensure!(
                url.len() <= 2048 && crate::recognizes(url),
                "Expected public Spotify URL"
            );
            ensure!(
                FORMATS.contains(&format.as_str()) && RATES.contains(&bitrate.as_str()),
                "Invalid format or bitrate"
            );
            ensure!(
                !providers.is_empty()
                    && providers.len() <= crate::providers::NAMES.len()
                    && providers
                        .iter()
                        .all(|p| crate::providers::NAMES.contains(&p.as_str())),
                "Invalid providers"
            );
        }
        Ok(())
    }
    pub fn query(&self, owner: &str) -> Result<String> {
        self.validate()?;
        Ok(format!("music:{}", serde_json::to_string(&(owner, self))?))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub text: String,
    #[serde(default)]
    pub skip_explicit: bool,
}
impl Search {
    pub async fn run(&self) -> Result<Vec<crate::Track>> {
        let q = self.text.trim();
        ensure!(
            !q.is_empty()
                && q.len() <= 256
                && !q.contains(['|', '/', '\\', ':'])
                && !q.chars().any(char::is_control),
            "Expected search text"
        );
        crate::spotify::Access {
            token: None,
            track_cache: None,
            ..Default::default()
        }
        .lookup(&format!("search:{q}"), self.skip_explicit)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_commands() {
        let mut req = serde_json::json!({"operation":"download","url":"https://open.spotify.com/track/1234567890123456789012","format":"mp3","bitrate":"128k","providers":["youtube-music"]});
        let valid = |v| serde_json::from_value::<Request>(v).is_ok_and(|r| r.validate().is_ok());
        assert!(valid(req.clone()));
        for key in [
            "output",
            "ffmpeg_args",
            "yt_dlp_args",
            "cookie_file",
            "owner",
            "url",
            "format",
            "bitrate",
            "providers",
        ] {
            let mut bad = req.clone();
            bad[key] = "../secret".into();
            assert!(!valid(bad));
        }
        req["providers"] = serde_json::json!(["--exec"]);
        assert!(!valid(req));
        assert!(!valid(
            serde_json::json!({"operation":"progress","owner":"other"})
        ));
    }
}
