use crate::{lyrics, providers};

/// Catalog filtering and format preferences. Local audio jobs use these settings.
#[derive(Debug, Clone)]
pub struct Options {
    pub skip_explicit: bool,
    pub restrict: bool,
    pub output: String,
    pub format: String,
    pub bitrate: String,
    pub threads: usize,
    pub overwrite: String,
    pub audio_providers: Vec<&'static str>,
    pub lyrics_providers: Vec<&'static str>,
    pub filter_results: bool,
    pub id3_separator: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            skip_explicit: false,
            restrict: false,
            output: "{artists} - {title}.{output-ext}".into(),
            format: "mp3".into(),
            bitrate: "128k".into(),
            threads: 4,
            overwrite: "skip".into(),
            audio_providers: vec![providers::ytmusic::NAME],
            lyrics_providers: vec![
                lyrics::genius::NAME,
                lyrics::azlyrics::NAME,
                lyrics::musixmatch::NAME,
            ],
            filter_results: true,
            id3_separator: "/".into(),
        }
    }
}
