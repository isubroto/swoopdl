//! `swoopdl-cli`'s commands. The app's program carries them (#25: one download
//! engine shipped, not two): `swoopdl-cli` (main.rs) is a small launcher that runs
//! `swoopdl --cli <arguments>`, and the app's `main` hands those to [`main`].

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::{Parser, Subcommand};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sdl_engine::download::{ConnStatus, MAX_CONNECTIONS_UNLOCKED, State};
use sdl_engine::{Destination, Download, Options, Proxy, Request};
use sdl_tools::music::Source as AudioSource;
use serde_json::json;

#[derive(Parser)]
#[command(
    version,
    about = "Swoopdl command line",
    long_about = "Swoopdl command line: downloads, videos and torrents without the \
                  window, and the running app's automation API. Guide: \
                  https://isubroto.github.io/swoopdl/help/command-line.html"
)]
struct Cli {
    /// Print JSON for programs: one object per line (`progress` events, then `done`, `paused`
    /// or `stopped`, for a download; one object for a question), `{"error": …}` on failure.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct LocalAudioArgs {
    #[command(flatten)]
    audio: AudioArgs,
    /// Local file or directory of files named by Spotify track ID.
    #[arg(long)]
    source: PathBuf,
}

#[derive(clap::Args)]
struct MetaArgs {
    #[command(flatten)]
    audio: AudioArgs,
    #[arg(long, required_unless_present = "redownload")]
    source: Option<PathBuf>,
    /// Resolve tagged audio or a catalog through providers in the requested format.
    #[arg(long, conflicts_with = "source")]
    redownload: bool,
    #[command(flatten)]
    search: LibrarySearch,
}

#[derive(clap::Args, Default)]
struct LibrarySearch {
    #[arg(long,value_delimiter=',',num_args=1..,default_value="youtube-music")]
    audio: Vec<String>,
    #[arg(long)]
    search_query: Option<String>,
    #[arg(long)]
    only_verified_results: bool,
    #[arg(long)]
    dont_filter_results: bool,
}

#[derive(clap::Args)]
struct FetchArgs {
    #[command(flatten)]
    audio: AudioArgs,
    /// One media page you have permission to download.
    #[arg(long)]
    url: String,
    #[command(flatten)]
    transfer: TransferArgs,
}

#[derive(clap::Args)]
struct MusicDownloadArgs {
    #[command(flatten)]
    audio: AudioArgs,
    /// Use local conversion for compatibility with earlier download commands.
    #[arg(long, conflicts_with_all = ["providers", "search_query", "only_verified_results", "dont_filter_results", "ffmpeg_args", "cookie_file", "proxy", "sponsor_block", "yt_dlp_args"])]
    source: Option<PathBuf>,
    /// Live search providers, in preference order.
    #[arg(long = "audio", value_delimiter = ',', num_args = 1.., default_value = "youtube-music")]
    providers: Vec<String>,
    #[arg(long)]
    search_query: Option<String>,
    #[arg(long)]
    only_verified_results: bool,
    #[arg(long)]
    dont_filter_results: bool,
    /// Audio encoder or filter settings, for example "-ar 44100 -ac 2".
    #[arg(long, allow_hyphen_values = true, default_value = "")]
    ffmpeg_args: String,
    #[command(flatten)]
    transfer: TransferArgs,
}

#[derive(clap::Args, Default)]
struct TransferArgs {
    #[arg(long)]
    cookie_file: Option<PathBuf>,
    #[arg(long)]
    proxy: Option<String>,
    #[arg(long)]
    sponsor_block: bool,
    /// Quoted yt-dlp network and extractor options.
    #[arg(long, allow_hyphen_values = true, default_value = "")]
    yt_dlp_args: String,
}

impl From<TransferArgs> for sdl_tools::video::audio::Options {
    fn from(args: TransferArgs) -> Self {
        Self {
            cookie_file: args.cookie_file,
            proxy: args.proxy,
            sponsor_block: args.sponsor_block,
            yt_dlp_args: args.yt_dlp_args,
        }
    }
}

#[derive(clap::Args)]
struct AudioArgs {
    /// Use this FFmpeg executable for this command only.
    #[arg(long)]
    ffmpeg: Option<PathBuf>,
    /// Spotify link, saved, search:query, or local catalog.
    input: String,
    #[arg(long, default_value = ".")]
    directory: PathBuf,
    #[arg(short, long, default_value = "{artists} - {title}.{output-ext}")]
    output: String,
    #[arg(long,value_parser=["mp3","flac","ogg","opus","m4a","wav"])]
    format: Option<String>,
    #[arg(long, default_value = "128k")]
    bitrate: String,
    #[arg(long, default_value_t = 4)]
    threads: usize,
    #[arg(long,default_value="skip",value_parser=["skip","metadata","force"])]
    overwrite: String,
    #[arg(long)]
    skip_explicit: bool,
    #[arg(long, default_value = "/")]
    id3_separator: String,
    /// Local JPEG or PNG.
    #[arg(long)]
    cover: Option<PathBuf>,
    #[command(flatten)]
    lyrics: LyricsArgs,
    #[arg(long, conflicts_with = "cover")]
    skip_album_art: bool,
    /// Retag existing outputs without downloading them again.
    #[arg(long)]
    force_update_metadata: bool,
    /// Prefer metadata from the downloaded source for tags.
    #[arg(long)]
    ytm_data: bool,
    /// Limit output names to ASCII letters, digits, dot, dash and underscore.
    #[arg(long,num_args=0..=1,default_missing_value="strict",default_value="none",value_parser=["strict","ascii","none"])]
    restrict: String,
    #[arg(long, default_value_t = 255)]
    max_filename_length: usize,
    #[arg(long)]
    scan_for_songs: bool,
    #[arg(long,num_args=0..,value_delimiter=',',default_missing_value="mp3,flac,ogg,opus,m4a,wav",value_parser=["mp3","flac","ogg","opus","m4a","wav"])]
    detect_formats: Vec<String>,
    #[arg(long)]
    create_skip_file: bool,
    #[arg(long)]
    respect_skip_file: bool,
    #[arg(long)]
    save_file: Option<PathBuf>,
    #[arg(long)]
    save_errors: Option<PathBuf>,
    #[arg(long)]
    print_errors: bool,
    #[arg(long)]
    add_unavailable: bool,
    /// Append newly written track URLs after processing.
    #[arg(long)]
    archive: Option<PathBuf>,
    /// Write a playlist of successfully rendered local files.
    #[arg(long,num_args=0..=1,default_missing_value="{list-name}.m3u8")]
    m3u: Option<PathBuf>,
}

#[derive(clap::Args, Default)]
struct LyricsArgs {
    /// Local file or ordered providers (genius, azlyrics, musixmatch, synced).
    #[arg(long, num_args=1..)]
    lyrics: Vec<PathBuf>,
    #[arg(long)]
    genius_access_token: Option<String>,
    #[arg(long, requires = "lyrics")]
    lyrics_provider: Option<String>,
    /// Write an LRC sidecar using supplied or online synchronized lyrics.
    #[arg(long)]
    generate_lrc: bool,
}

impl LyricsArgs {
    fn resolve(self) -> anyhow::Result<(Option<String>, sdl_tools::music::Metadata)> {
        let mut providers = Vec::new();
        let mut lyrics = None;
        if let [path] = self.lyrics.as_slice()
            && (path.is_file()
                || self.lyrics_provider.is_some()
                || path.components().count() > 1
                || path.extension().is_some())
        {
            lyrics = Some(std::fs::read_to_string(path)?);
        } else {
            for name in self
                .lyrics
                .iter()
                .flat_map(|s| s.to_str().unwrap_or_default().split(','))
            {
                anyhow::ensure!(
                    sdl_music::lyrics::NAMES.contains(&name) || name == "synced",
                    "Unknown lyrics provider or missing lyrics file"
                );
                providers.push(name.to_owned());
            }
        }
        if let (Some(provider), Some(raw)) = (self.lyrics_provider, lyrics.as_ref()) {
            lyrics = Some(sdl_music::lyrics::extract(&provider, raw)?);
        }
        if self.generate_lrc
            && let Some(raw) = &lyrics
        {
            lyrics = Some(sdl_music::lyrics::extract("synced", raw)?);
        }
        let settings = sdl_tools::music::Metadata {
            providers,
            genius_token: self
                .genius_access_token
                .or_else(|| std::env::var("GENIUS_ACCESS_TOKEN").ok()),
            generate_lrc: self.generate_lrc,
            ..Default::default()
        };
        Ok((lyrics, settings))
    }
}

mod library;
mod library_sync;
mod music_config;
mod spotify;
enum AudioMode {
    Convert,
    Meta,
    Redownload,
}
async fn process_audio(
    access: &sdl_music::spotify::Access,
    args: AudioArgs,
    source: AudioSource,
    filter_results: bool,
    mode: AudioMode,
    json: bool,
) -> anyhow::Result<()> {
    let mut args = args;
    let metadata_only = matches!(mode, AudioMode::Meta);
    let path = PathBuf::from(&args.input);
    let mut tracks = if matches!(mode, AudioMode::Redownload)
        && !sdl_music::catalog::is_catalog(&path)
        && path.exists()
    {
        let urls =
            tokio::task::spawn_blocking(move || sdl_tools::music::tagged_urls(&path)).await??;
        let mut tracks = Vec::new();
        for url in urls {
            tracks.extend(access.lookup(&url, args.skip_explicit).await?);
        }
        tracks
    } else {
        access.load(&args.input, args.skip_explicit).await?
    };
    library::outputs(&mut args, &tracks)?;
    if let Some(path) = &args.archive {
        anyhow::ensure!(
            Some(path) != args.m3u.as_ref(),
            "Playlist and archive paths must differ"
        );
        sdl_music::archive::filter(path, &mut tracks)?;
        if tracks.is_empty() {
            if json {
                emit(json!({"tracks":0}));
            } else {
                println!("No new tracks");
            }
            return Ok(());
        }
    }
    if let Some(path) = &args.m3u {
        anyhow::ensure!(!path.try_exists()?, "Playlist already exists");
    }
    anyhow::ensure!(!tracks.is_empty(), "No tracks selected");
    let format = match (args.format, &source) {
        (Some(f), _) => f,
        (None, AudioSource::Local(path)) if metadata_only => path
            .extension()
            .and_then(|e| e.to_str())
            .context("Set --format for metadata batches")?
            .to_ascii_lowercase(),
        _ => "mp3".into(),
    };
    let (lyrics, mut settings) = args.lyrics.resolve()?;
    settings.force_update = args.force_update_metadata;
    settings.skip_album_art = args.skip_album_art;
    settings.ytm_data = args.ytm_data;
    let opts = sdl_music::Options {
        output: args.output,
        restrict: args.restrict == "strict",
        ascii: args.restrict == "ascii",
        max_filename_length: args.max_filename_length,
        scan_for_songs: args.scan_for_songs,
        detect_formats: args.detect_formats,
        create_skip_file: args.create_skip_file,
        respect_skip_file: args.respect_skip_file,
        format,
        bitrate: args.bitrate,
        threads: args.threads,
        overwrite: args.overwrite,
        id3_separator: args.id3_separator,
        skip_explicit: args.skip_explicit,
        filter_results,
        ..Default::default()
    };
    let job = sdl_tools::music::Job {
        source,
        directory: args.directory,
        opts,
        cover: args.cover,
        lyrics,
        metadata_only,
    };
    let mut errors = Vec::new();
    let mut completed = Vec::new();
    let mut files = Vec::new();
    let job_detect = job.opts.scan_for_songs || !job.opts.detect_formats.is_empty();
    let rows = music_config::render(job, tracks.clone(), settings, args.ffmpeg.as_deref()).await?;
    for (row, song) in rows.into_iter().zip(&tracks) {
        let detected = row.skipped
            && job_detect
            && matches!(
                row.skip_reason,
                Some("skipped (already exists)" | "skipped (detected existing audio)")
            )
            && row.path.is_file();
        if (!row.skipped && row.error.is_none()) || detected || args.add_unavailable {
            if !row.path.as_os_str().is_empty() {
                files.push(row.path.clone());
            }
            completed.push(song.clone());
        }
        if let Some(error) = &row.error {
            errors.push(format!("{}  {}", song.url, error));
        }
        if json {
            emit(json!(row));
        } else {
            println!(
                "{}  {}",
                row.path.display(),
                row.error.as_deref().or(row.skip_reason).unwrap_or("saved")
            );
        }
    }
    if let Some(path) = args.save_file {
        sdl_music::save(&path, &tracks)?;
    }
    library::errors(&errors, args.print_errors, args.save_errors.as_deref())?;
    let failed = errors.len();
    if !completed.is_empty() {
        if let Some(path) = args.m3u {
            sdl_music::m3u::local(&path, &files)?;
        }
        if let Some(path) = args.archive {
            sdl_music::archive::record(&path, &completed)?;
        }
    }
    anyhow::ensure!(failed == 0, "{failed} track(s) failed");
    Ok(())
}

#[derive(Subcommand)]
enum Music {
    /// Write a new settings file without credentials.
    #[command(long_flag = "generate-config")]
    GenerateConfig { path: Option<PathBuf> },
    /// Install FFmpeg using Swoopdl's verified installer.
    #[command(long_flag = "download-ffmpeg")]
    DownloadFfmpeg,
    /// Install the checksum-pinned Deno runtime.
    #[command(long_flag = "download-deno")]
    DownloadDeno,
    /// Check the desktop app's configured release feed.
    #[command(long_flag = "check-for-updates")]
    CheckForUpdates,
    /// Rank a saved response or search live with --audio.
    Match {
        input: String,
        #[arg(required_unless_present = "audio")]
        provider: Option<String>,
        #[arg(required_unless_present = "audio")]
        file: Option<PathBuf>,
        /// Search in order using youtube-music, youtube, soundcloud, bandcamp, piped or sliderkz.
        #[arg(long, value_delimiter = ',', num_args = 1.., conflicts_with_all = ["provider", "file", "isrc"])]
        audio: Vec<String>,
        #[arg(long, requires = "audio")]
        search_query: Option<String>,
        #[arg(long)]
        isrc: bool,
        #[arg(long)]
        only_verified_results: bool,
        #[arg(long)]
        dont_filter_results: bool,
    },

    /// Convert and tag selected local audio files.
    Convert(Box<LocalAudioArgs>),
    /// Match and download catalog tracks, or convert local files with --source.
    Download(Box<MusicDownloadArgs>),
    /// Download and convert one explicit URL with a single track's metadata.
    Fetch(Box<FetchArgs>),
    /// Write a tagged copy of local audio without re-encoding.
    Meta(Box<MetaArgs>),

    /// Normalize a local provider result JSON file. No audio is requested.
    Inspect { provider: String, file: PathBuf },
    /// Extract text from a local Genius, AZLyrics, Musixmatch or synced lyrics file.
    Lyrics { provider: String, file: PathBuf },
    /// Write a fresh snapshot. With --directory, download or import new tracks.
    Sync {
        url: String,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        previous: Option<PathBuf>,
        /// Import new tracks from a local directory named by track IDs.
        #[arg(long, requires = "directory", conflicts_with_all = ["audio", "search_query", "only_verified_results", "dont_filter_results", "proxy", "cookie_file", "yt_dlp_args", "sponsor_block"])]
        source: Option<PathBuf>,
        #[arg(long)]
        directory: Option<PathBuf>,
        #[command(flatten)]
        changes: Box<library_sync::Changes>,
        #[arg(long)]
        skip_explicit: bool,
    },
    /// Write track metadata to a new JSON file or Spotify links to .m3u8.
    Save {
        url: String,
        #[arg(long)]
        preload: bool,
        #[command(flatten)]
        search: LibrarySearch,
        #[arg(short, long, alias = "save-file")]
        output: PathBuf,
        /// Skip archived URLs and append new ones after a successful export.
        #[arg(long)]
        archive: Option<PathBuf>,
        #[arg(long)]
        skip_explicit: bool,
    },
    /// List matched audio links in source order.
    Url {
        url: String,
        #[arg(long)]
        spotify_only: bool,
        #[command(flatten)]
        search: LibrarySearch,
        #[arg(long)]
        skip_explicit: bool,
    },
}

#[derive(Subcommand)]
enum Cmd {
    /// Look up Spotify metadata, manage catalogs or process audio.
    #[command(version, disable_version_flag = true)]
    Music {
        #[command(flatten)]
        controls: Box<music_config::Controls>,
        #[command(flatten)]
        spotify: Box<spotify::Args>,
        #[command(subcommand)]
        action: Music,
    },
    /// Download a URL. Ctrl+C pauses; continue later with `resume`.
    Get {
        /// HTTP, FTP, or eD2k file URL.
        #[arg(value_parser = sdl_engine::parse_url)]
        url: url::Url,
        /// Folder to save into (name from the server), or a file path ending in a name.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// Maximum connections (1 to 128).
        #[arg(short, long,
              value_parser = clap::value_parser!(u32).range(1..=MAX_CONNECTIONS_UNLOCKED as i64))]
        connections: Option<u32>,
        /// Extra request header, e.g. "Referer: https://example.com/" (repeatable).
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// The finished file must have this hash: hex MD5 / SHA-1 / SHA-256 / SHA-512 / CRC32,
        /// optionally named ("sha256:…").
        #[arg(long, value_parser = parse_checksum)]
        checksum: Option<sdl_engine::verify::Hash>,
        /// The DNS that looks the names up: "system" (the default); a service and how to ask it,
        /// "cloudflare-https", "quad9-tls", "google-plain", "adguard-https", "nextdns-tls"; DNS
        /// servers' addresses, "9.9.9.9,149.112.112.112"; or a DNS-over-HTTPS address,
        /// "https://dns.example/dns-query". No falling back to the system's DNS.
        #[arg(long, default_value = "system", value_parser = parse_dns)]
        dns: sdl_engine::DnsChoice,
        /// The network adapter every connection goes through (#35): its name ("Ethernet",
        /// "wg0") or one of its addresses. When it isn't there or has no address, nothing is
        /// sent and the download fails.
        #[arg(long)]
        adapter: Option<String>,
        /// Download the address itself, never through a debrid account. Without it, a link
        /// from a file host that an account in the app's Options → Accounts takes goes through
        /// that account, as in the app.
        #[arg(long)]
        direct: bool,
        #[command(flatten)]
        ed2k: Ed2kArgs,
    },
    /// The running app's downloads, as JSON (automation API; turn it on with `api on`).
    Status,
    /// Install (or update) yt-dlp for video downloads: its checksum list is verified against
    /// yt-dlp's signing key, the program against that list.
    InstallYtdlp,
    /// Install (or update) ffmpeg, for the video qualities that merge video and audio: BtbN's
    /// LGPL build, checked against its release's SHA-256 list (Windows; elsewhere the system's).
    InstallFfmpeg,
    /// Install (or update) gallery-dl for image galleries: its checksum list is verified against
    /// its author's signing key, the program against that list (Windows and Linux x86-64).
    InstallGalleryDl,
    /// Install the checksum-pinned Kelpie helper for eD2k transfers.
    InstallKelpie,
    /// Refresh the managed eD2k server list and Kad bootstrap list.
    RefreshEd2kLists,
    /// Download an image gallery's files with gallery-dl (needs `install-gallery-dl`).
    GalleryGet {
        /// The gallery's address (a Wikimedia Commons category, a Flickr album, ...).
        url: String,
        /// Folder to save into: a folder named after the gallery is made there.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// At most this many files (the first the site lists).
        #[arg(long)]
        limit: Option<u64>,
        /// The network adapter gallery-dl goes through (#35), as `get --adapter`.
        #[arg(long)]
        adapter: Option<String>,
    },
    /// What video a page holds, and the choices to download (needs `install-ytdlp`).
    VideoInfo {
        /// The page's address (YouTube, Vimeo, ...).
        url: String,
    },
    /// Download a video with yt-dlp (needs `install-ytdlp`).
    VideoGet {
        /// The page's address.
        url: String,
        /// Which quality: a choice's selector from `video-info` (e.g. "b[height=360]"); "b" is
        /// the best single file; "ba" the sound alone as the site has it (not converted);
        /// "mp3:320", "mp3:256", "mp3:192" or "mp3:128" the sound as an MP3 at that bitrate,
        /// "mp3:0" at its best variable one; "opus:" as Opus; "flac:" as FLAC (lossless, but it
        /// can't add quality a lossy source doesn't have). Conversions need ffmpeg.
        #[arg(short, long, default_value = "b")]
        format: String,
        /// Folder to save into.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// Subtitles to save beside the video: language codes from `video-info`, separated by
        /// commas ("en,fr"), "all" for every one the uploader gave, or "none".
        #[arg(long, default_value = "none")]
        subs: String,
        /// Take the subtitles from the site's automatic captions instead of the uploader's.
        #[arg(long)]
        auto_subs: bool,
        /// Put the subtitles into the video file instead of beside it (needs ffmpeg; MP4/MKV).
        #[arg(long)]
        embed_subs: bool,
        /// The network adapter yt-dlp (and the ffmpeg it starts) goes through (#35), as
        /// `get --adapter`.
        #[arg(long)]
        adapter: Option<String>,
    },
    /// The videos of a playlist or a channel, listed as they come (needs `install-ytdlp`).
    PlaylistInfo {
        /// The playlist's or channel's address.
        url: String,
        /// The first entry (from 1).
        #[arg(long, default_value_t = 1)]
        from: u64,
        /// How many entries at most (none: to the end of the list).
        #[arg(long)]
        count: Option<u64>,
    },
    /// Download a playlist's or channel's videos one after another (needs `install-ytdlp`).
    PlaylistGet {
        /// The playlist's or channel's address.
        url: String,
        /// One quality for all: a selector such as "bv*[height<=720]+ba/b[height<=720]", "ba",
        /// "mp3:0" (as for `video-get`); by default each video's best.
        #[arg(short, long, default_value = "bv*+ba/b")]
        format: String,
        /// Folder to save into: a folder named after the list is made there.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// The first entry (from 1).
        #[arg(long, default_value_t = 1)]
        from: u64,
        /// How many entries at most (none: to the end of the list).
        #[arg(long)]
        count: Option<u64>,
    },
    /// Make a .torrent of a file or folder (no trackers; peers find it through the DHT).
    TorrentCreate {
        /// The file or folder to share.
        path: PathBuf,
        /// The .torrent file to write.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// What a torrent holds: its name, files (numbered) and size.
    TorrentInfo {
        /// A magnet link or a .torrent file.
        source: String,
    },
    /// Download a torrent.
    TorrentGet {
        /// A magnet link or a .torrent file.
        source: String,
        /// Folder to save into.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// Only these files, by their numbers in `torrent-info` (e.g. 0,2); all by default.
        #[arg(long, value_delimiter = ',')]
        files: Option<Vec<usize>>,
        /// Stop after this many seconds (a test run).
        #[arg(long)]
        seconds: Option<u64>,
        /// Use the torrent's files already in the folder: what matches the torrent is kept, the
        /// rest downloaded into them. Without it, such files stop the download.
        #[arg(long)]
        use_existing: bool,
    },
    /// Pause downloads in the running app, by their ids from `status` (automation API).
    Pause {
        /// Download ids.
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Start (or resume) downloads in the running app, by id (automation API).
    Start {
        /// Download ids.
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Take downloads off the running app's list, keeping their files (automation API).
    Remove {
        /// Download ids.
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Take downloads off the running app's list and delete their files (automation API).
    Delete {
        /// Download ids.
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Show a new code that pairs a phone or a browser with the running app's remote control
    /// (#141, #157): its address, the code and a QR code to scan.
    Pair,
    /// Turn the running app's automation API on or off (off by default).
    Api {
        /// on or off.
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Continue a paused or interrupted download from its `.sdl.json` state file.
    Resume {
        /// The `<file>.sdl.json` next to the unfinished download.
        state: PathBuf,
        /// Maximum connections (1 to 128).
        #[arg(short, long,
              value_parser = clap::value_parser!(u32).range(1..=MAX_CONNECTIONS_UNLOCKED as i64))]
        connections: Option<u32>,
        /// Extra request header, e.g. "Cookie: id=1" (repeatable).
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Verify the completed file against this expected checksum (see `get`).
        #[arg(long, value_parser = parse_checksum)]
        checksum: Option<sdl_engine::verify::Hash>,
        /// Continue from the address itself, never through a debrid account (see `get`).
        #[arg(long)]
        direct: bool,
        #[command(flatten)]
        ed2k: Ed2kArgs,
    },
}

#[derive(clap::Args, Default)]
struct Ed2kArgs {
    /// Use this server.met for eD2k peer discovery.
    #[arg(long)]
    ed2k_server_list: Option<PathBuf>,
    /// Use this nodes.dat when Kad is enabled.
    #[arg(long)]
    ed2k_node_list: Option<PathBuf>,
    /// Enable Kad for eD2k.
    #[arg(long)]
    ed2k_kad: bool,
    /// Map the eD2k listen ports on the router.
    #[arg(long)]
    ed2k_port_mapping: bool,
    /// eD2k TCP and UDP listen port. Zero picks a free port.
    #[arg(long, default_value_t)]
    ed2k_port: u16,
    /// eD2k upload cap in KiB/s. Zero means unlimited.
    #[arg(long, default_value_t)]
    ed2k_upload_kib: u32,
}

impl Ed2kArgs {
    fn options(self) -> sdl_engine::Ed2kOptions {
        sdl_tools::kelpie::with_managed(sdl_engine::Ed2kOptions {
            server_list: self.ed2k_server_list,
            node_list: self.ed2k_node_list,
            enable_kad: self.ed2k_kad,
            enable_upnp: self.ed2k_port_mapping,
            port: self.ed2k_port,
            upload_kib: self.ed2k_upload_kib,
            ..Default::default()
        })
    }
}

/// What [`Accounts::unlocker`] gives: the unlocker, or why the services couldn't say.
pub type Unlocking<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<Option<std::sync::Arc<dyn sdl_engine::Unlocker>>, String>,
            > + Send
            + 'a,
    >,
>;

/// The debrid accounts the command line downloads through (#44): the ones in the app's Options
/// → Accounts. The app keeps them in the system's keychain, which this library doesn't read: the
/// app's program hands them over ([`main_with`]).
pub trait Accounts: Send + Sync {
    fn spotify_read(&self, _key: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
    fn spotify_write(&self, _key: &str, _secret: &str) -> anyhow::Result<()> {
        anyhow::bail!("Spotify keychain unavailable")
    }
    /// The unlocker for `url`: the first account, in the user's order, whose service takes its
    /// host, the services asked through `net` (the download's own DNS, proxy and adapter).
    /// `Ok(None)`: no account takes it, or there is none. `Err`: none of the services that
    /// answered takes it, and one didn't say which hosts it takes (in English).
    fn unlocker<'a>(&'a self, url: &'a url::Url, net: &'a Options) -> Unlocking<'a>;
}

/// `opts` with the unlocker for `url` (#44), unless `direct` or there are no accounts; says
/// which service the download goes through.
async fn through_account(
    accounts: Option<&dyn Accounts>,
    url: &url::Url,
    direct: bool,
    mut opts: Options,
    json: bool,
) -> anyhow::Result<Options> {
    let Some(accounts) = accounts.filter(|_| !direct) else {
        return Ok(opts);
    };
    // As the app: a service that can't say which hosts it takes isn't asked; the address is
    // downloaded itself (said on stderr, not in the JSON output).
    let unlocker = accounts.unlocker(url, &opts).await.unwrap_or_else(|e| {
        eprintln!("warning: {e}; downloading the address itself");
        None
    });
    if let Some(u) = &unlocker {
        if json {
            emit(json!({ "event": "through", "service": u.name() }));
        } else {
            println!("through {}", u.name());
        }
    }
    opts.unlocker = unlocker;
    Ok(opts)
}

/// One JSON line on stdout (`--json`).
fn emit(v: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// A failure already printed (the app's own `{"error"}` answer): exit 1, print nothing more.
#[derive(Debug)]
struct Reported;

impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("reported")
    }
}

impl std::error::Error for Reported {}

/// Ask the running app (automation API) and print its answer, which is JSON already; an
/// `{"error"}` answer fails the command.
fn ask(cmd: sdl_ipc::Command) -> anyhow::Result<()> {
    let answer =
        sdl_ipc::request(&cmd).map_err(|e| anyhow::anyhow!("Swoopdl isn't running ({e})"))?;
    println!("{answer}");
    if serde_json::from_str::<sdl_ipc::api::ErrorAnswer>(&answer).is_ok() {
        return Err(Reported.into());
    }
    Ok(())
}

/// `pair`: a new pairing code from the running app, printed for a person.
fn pair() -> anyhow::Result<()> {
    let answer = sdl_ipc::request(&sdl_ipc::Command {
        pair: true,
        ..Default::default()
    })
    .map_err(|e| anyhow::anyhow!("Swoopdl isn't running ({e})"))?;
    match sdl_ipc::api::parse::<sdl_ipc::api::PairAnswer>(&answer).map_err(anyhow::Error::msg)? {
        Ok(a) => {
            println!("{}", a.qr);
            println!(
                "Open {} on the phone (or scan the code above),",
                a.urls.join("  or  ")
            );
            println!(
                "then enter the code {} {} (it works once, for {} minutes).",
                a.code.get(..4).unwrap_or_default(),
                a.code.get(4..).unwrap_or_default(),
                a.minutes
            );
            Ok(())
        }
        Err(e) => {
            eprintln!("{}", e.error);
            Err(Reported.into())
        }
    }
}

/// An automation API action on the running app's downloads; prints its answer.
fn act(action: &str, ids: Vec<u64>) -> anyhow::Result<()> {
    ask(sdl_ipc::Command {
        action: Some(action.into()),
        ids,
        ..Default::default()
    })
}

/// The first argument the launcher starts the app's program with: run these commands, not the
/// window. On Windows the launcher adds its process id (`--cli=1234`), see [`Launch`].
pub const FLAG: &str = "--cli";

/// The launcher's name, which the commands' help and messages show.
pub const NAME: &str = "swoopdl-cli";

/// The app's program, started for the command line.
pub struct Launch {
    /// Windows: the launcher's process id, `--cli=<id>`. The program ends if the launcher is
    /// killed, as one process would: a script that kills it (a time limit) doesn't leave a
    /// download going on unseen.
    pub launcher: Option<u32>,
    /// The command line's arguments, without the program's name.
    pub args: Vec<OsString>,
}

/// Was the app's program started for the command line? `args` are its own (`std::env::args_os`):
/// [`FLAG`] first, or on Linux and macOS a program named [`NAME`] (a link to the app's program
/// works as the launcher there; on Windows the app is a windowed program, which a console
/// doesn't wait for, so it needs the launcher).
pub fn launched(args: Vec<OsString>) -> Option<Launch> {
    let mut args = args.into_iter();
    let program = args.next()?;
    let rest: Vec<OsString> = args.collect();
    if let Some(first) = rest.first().and_then(|a| a.to_str()) {
        let launcher = if first == FLAG {
            Some(None)
        } else {
            first
                .strip_prefix(FLAG)
                .and_then(|r| r.strip_prefix('='))
                .and_then(|id| id.parse().ok())
                .map(Some)
        };
        if let Some(launcher) = launcher {
            return Some(Launch {
                launcher,
                args: rest[1..].to_vec(),
            });
        }
    }
    let by_name = std::path::Path::new(&program)
        .file_name()
        .is_some_and(|n| n == NAME);
    (cfg!(unix) && by_name).then_some(Launch {
        launcher: None,
        args: rest,
    })
}

/// Run the command line `args` (without the program's name): what `swoopdl-cli`
/// does, its output, and its exit code (1 when a command fails).
pub fn main(args: Vec<OsString>) -> ExitCode {
    main_with(args, None)
}

/// [`main`], downloading through the app's debrid `accounts` (#44).
pub fn main_with(args: Vec<OsString>, accounts: Option<&dyn Accounts>) -> ExitCode {
    main_with_updates(args, accounts, || async {
        anyhow::bail!("Update check requires the desktop app")
    })
}

/// The desktop host supplies its existing release feed and network policy.
pub fn main_with_updates<F: Future<Output = anyhow::Result<Option<String>>>>(
    args: Vec<OsString>,
    accounts: Option<&dyn Accounts>,
    check: impl FnOnce() -> F,
) -> ExitCode {
    let json = args.iter().any(|a| a == "--json");
    let cli = match music_config::parse(args) {
        Ok(cli) => cli,
        Err(error) => {
            if let Some(e) = error.downcast_ref::<clap::Error>() {
                e.exit();
            }
            if json {
                emit(json!({"error":error.to_string()}))
            } else {
                eprintln!("Error: {error}")
            }
            return ExitCode::FAILURE;
        }
    };
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let json = cli.json;
    let controls = if let Cmd::Music { controls, .. } = &cli.cmd {
        Some(controls.as_ref().clone())
    } else {
        None
    };
    let start = Instant::now();
    if let Some(c) = &controls {
        c.log("DEBUG", "Starting music command");
    }
    let result = if matches!(
        cli.cmd,
        Cmd::Music {
            action: Music::CheckForUpdates,
            ..
        }
    ) {
        rt.block_on(check()).map(|latest| {
            if json {
                emit(json!({"current":env!("CARGO_PKG_VERSION"),"update":latest}));
            } else if let Some(version) = latest {
                println!("Swoopdl {version} available");
            } else {
                println!("Swoopdl is up to date");
            }
        })
    } else {
        rt.block_on(run(cli.cmd, json, accounts))
    };
    if let Some(c) = &controls {
        if c.profile {
            eprintln!("music elapsed_ms={}", start.elapsed().as_millis());
        }
        if result.is_ok() {
            c.log("INFO", "Music command completed");
        }
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is::<Reported>() => ExitCode::FAILURE,
        Err(e) => {
            if json {
                emit(json!({ "error": format!("{e:#}") }));
            } else {
                eprintln!("Error: {e:?}");
            }
            ExitCode::FAILURE
        }
    }
}

async fn run(cmd: Cmd, json: bool, accounts: Option<&dyn Accounts>) -> anyhow::Result<()> {
    match cmd {
        Cmd::Music {
            spotify, action, ..
        } => {
            match action {
                Music::GenerateConfig { path } => return music_config::generate(path, json),
                Music::DownloadFfmpeg => return music_config::install(false, json).await,
                Music::DownloadDeno => return music_config::install(true, json).await,
                Music::CheckForUpdates => anyhow::bail!("Update check requires the desktop app"),
                _ => {}
            }
            let access = spotify.access(accounts).await?;

            let (url, skip, output, archive, search, spotify_only) = match action {
                Music::GenerateConfig { .. }
                | Music::DownloadFfmpeg
                | Music::DownloadDeno
                | Music::CheckForUpdates => unreachable!(),
                Music::Meta(args) => {
                    let mut audio = args.audio;
                    let source = if args.redownload {
                        AudioSource::Provider(args.search.provider())
                    } else {
                        let src = args.source.context("Select a local source")?;
                        if audio.format.is_none() && src.is_dir() {
                            audio.format = library::local_format(&src)?;
                        }
                        AudioSource::Local(src)
                    };
                    return tokio::select! {
                        result=process_audio(&access,audio,source,!args.search.dont_filter_results,if args.redownload{AudioMode::Redownload}else{AudioMode::Meta},json)=>result,
                        _=tokio::signal::ctrl_c()=>anyhow::bail!("Cancelled"),
                    };
                }
                Music::Convert(args) => {
                    return tokio::select! {
                    result=process_audio(&access,args.audio,AudioSource::Local(args.source),true,AudioMode::Convert,json)=>result,
                    _=tokio::signal::ctrl_c()=>anyhow::bail!("Cancelled"),
                    };
                }
                Music::Download(args) => {
                    let source = match args.source {
                        Some(path) => AudioSource::Local(path),
                        None => AudioSource::Provider(sdl_tools::music::Provider {
                            audio: args.providers,
                            search_query: args.search_query,
                            only_verified_results: args.only_verified_results,
                            ffmpeg_args: args.ffmpeg_args,
                            options: args.transfer.into(),
                        }),
                    };
                    return tokio::select! {
                        result = process_audio(&access,args.audio, source, !args.dont_filter_results, AudioMode::Convert, json) => result,
                        _ = tokio::signal::ctrl_c() => anyhow::bail!("Cancelled"),
                    };
                }
                Music::Fetch(args) => {
                    let remote = sdl_tools::music::RemoteAudio {
                        url: args.url,
                        options: args.transfer.into(),
                    };
                    return tokio::select! {
                        result = process_audio(&access,args.audio, AudioSource::Url(remote), true, AudioMode::Convert, json) => result,
                        _ = tokio::signal::ctrl_c() => anyhow::bail!("Cancelled"),
                    };
                }
                Music::Match {
                    input,
                    provider,
                    file,
                    audio,
                    search_query,
                    isrc,
                    only_verified_results,
                    dont_filter_results,
                } => {
                    let songs = access.load(&input, false).await?;
                    anyhow::ensure!(songs.len() == 1, "Select exactly one track");
                    if !audio.is_empty() {
                        let options = sdl_music::matching::SearchOptions {
                            search_query: search_query.as_deref(),
                            only_verified_results,
                            dont_filter_results,
                        };
                        let found = sdl_tools::music::find(&songs[0], &audio, &options)
                            .await?
                            .context("No matching track")?;
                        if json {
                            emit(json!(found));
                        } else {
                            println!(
                                "{}  {}  {:.2}",
                                found.url, found.candidate.name, found.score
                            );
                        }
                        return Ok(());
                    }
                    let provider = provider.context("Missing saved provider")?;
                    let file = file.context("Missing provider response file")?;
                    let data = serde_json::from_reader(std::io::BufReader::new(
                        std::fs::File::open(file)?,
                    ))?;
                    let rows = sdl_music::providers::parse(&provider, &data)?;
                    let (candidate, score) = sdl_music::matching::best(
                        &songs[0],
                        &rows,
                        isrc,
                        only_verified_results,
                        !dont_filter_results,
                    )
                    .context("No matching track")?;
                    if json {
                        emit(json!({"candidate":candidate,"score":score}));
                    } else {
                        println!("{}  {}  {score:.2}", candidate.result_id, candidate.name);
                    }
                    return Ok(());
                }
                Music::Inspect { provider, file } => {
                    let data = serde_json::from_reader(std::io::BufReader::new(
                        std::fs::File::open(file)?,
                    ))?;
                    for row in sdl_music::providers::parse(&provider, &data)? {
                        if json {
                            emit(json!(row));
                        } else {
                            println!("{} - {} ({}s)", row.author, row.name, row.duration);
                        }
                    }
                    return Ok(());
                }
                Music::Lyrics { provider, file } => {
                    let text =
                        sdl_music::lyrics::extract(&provider, &std::fs::read_to_string(file)?)?;
                    if json {
                        emit(json!({"provider":provider, "lyrics":text}));
                    } else {
                        println!("{text}");
                    }
                    return Ok(());
                }
                Music::Sync {
                    url,
                    skip_explicit,
                    output,
                    previous,
                    source,
                    directory,
                    changes,
                } => {
                    let sync = library_sync::Sync {
                        url,
                        skip_explicit,
                        output,
                        previous,
                        source,
                        directory,
                        changes: *changes,
                    };
                    return tokio::select! {
                        result=sync.run(&access,json)=>result,
                        _=tokio::signal::ctrl_c()=>anyhow::bail!("Cancelled"),
                    };
                }
                Music::Save {
                    preload,
                    search,
                    url,
                    skip_explicit,
                    output,
                    archive,
                } => (
                    url,
                    skip_explicit,
                    Some(output),
                    archive,
                    preload.then_some(search),
                    false,
                ),
                Music::Url {
                    url,
                    skip_explicit,
                    search,
                    spotify_only,
                } => (url, skip_explicit, None, None, Some(search), spotify_only),
            };
            let mut tracks = tokio::select! {
                result = access.load(&url, skip) => result?,
                _ = tokio::signal::ctrl_c() => anyhow::bail!("Cancelled"),
            };
            if let Some(path) = output {
                if let Some(file) = &archive {
                    anyhow::ensure!(*file != path, "Archive and export paths must differ");
                    sdl_music::archive::filter(file, &mut tracks)?;
                    if tracks.is_empty() {
                        if json {
                            emit(json!({"saved":null, "tracks":0}));
                        } else {
                            println!("No new tracks");
                        }
                        return Ok(());
                    }
                }
                if let Some(search) = search {
                    for song in &mut tracks {
                        let link = search.link(song).await?;
                        song.fields.insert("download_url".into(), link.into());
                    }
                }
                sdl_music::save(&path, &tracks)?;
                if let Some(file) = archive {
                    sdl_music::archive::record(&file, &tracks)
                        .map_err(|e| anyhow::anyhow!("Export saved, archive update failed: {e}"))?;
                }
                if json {
                    emit(json!({"saved":path, "tracks":tracks.len()}));
                } else {
                    println!("Saved {} tracks to {}", tracks.len(), path.display());
                }
            } else {
                let search = search.context("Missing audio options")?;
                let mut failed = 0;
                for track in tracks {
                    let link = if spotify_only {
                        track.url.clone()
                    } else {
                        match search.link(&track).await {
                            Ok(url) => url,
                            Err(e) => {
                                failed += 1;
                                if json {
                                    emit(json!({"spotify_url":track.url,"error":e.to_string()}));
                                } else {
                                    eprintln!("{}  {e}", track.url);
                                }
                                continue;
                            }
                        }
                    };
                    if json {
                        if spotify_only {
                            emit(json!(track));
                        } else {
                            emit(json!({"url":link,"spotify_url":track.url}));
                        }
                    } else {
                        println!("{link}");
                    }
                }
                anyhow::ensure!(failed == 0, "{failed} track(s) unmatched");
            }
            Ok(())
        }
        Cmd::Get {
            url,
            output,
            connections,
            headers,
            checksum,
            dns,
            adapter,
            direct,
            ed2k,
        } => {
            let dest = if output.is_dir() {
                Destination::Dir(output)
            } else {
                Destination::File(output)
            };
            let mut headers = parse_headers(&headers)?;
            let opts = Options {
                ed2k: if url.scheme() == "ed2k" {
                    ed2k.options()
                } else {
                    Default::default()
                },
                checksum,
                dns,
                // Worked out once, as the app does each second (a missing adapter: Down).
                route: adapter.map_or(sdl_engine::Route::Any, |a| {
                    sdl_engine::net::route_for(&a, &sdl_engine::net::adapters())
                }),
                ..opts(connections.unwrap_or_else(|| Options::default().max_connections))
            };
            let mut opts = through_account(accounts, &url, direct, opts, json).await?;
            site_settings(&url, connections, &mut headers, &mut opts)?;
            let req = Request { url, headers, dest };
            watch(Download::start(req, opts), json).await
        }
        Cmd::InstallYtdlp => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let i = sdl_tools::install_latest(&dir, &sdl_tools::net(Proxy::System), None).await?;
            if json {
                emit(json!({ "tool": "yt-dlp", "version": i.version, "path": i.exe }));
            } else {
                println!(
                    "yt-dlp {} verified and installed: {}",
                    i.version,
                    i.exe.display()
                );
            }
            Ok(())
        }
        Cmd::InstallKelpie => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let i = sdl_tools::kelpie::install(&dir, &sdl_tools::net(Proxy::System)).await?;
            if json {
                emit(json!({ "tool": "kelpie", "version": i.version, "path": i.exe }));
            } else {
                println!(
                    "Kelpie {} verified and installed at {}",
                    i.version,
                    i.exe.display()
                );
            }
            Ok(())
        }
        Cmd::RefreshEd2kLists => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let net = sdl_tools::net(Proxy::System);
            let (servers, nodes) = tokio::join!(
                sdl_tools::kelpie::refresh_list(&dir, &net, false),
                sdl_tools::kelpie::refresh_list(&dir, &net, true),
            );
            servers?;
            nodes?;
            if json {
                emit(json!({ "refreshed": ["server.met", "nodes.dat"] }));
            } else {
                println!("Refreshed server.met and nodes.dat");
            }
            Ok(())
        }
        Cmd::InstallFfmpeg => music_config::install(false, json).await,
        Cmd::InstallGalleryDl => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let i = sdl_tools::gallery::install_latest(&dir, &sdl_tools::net(Proxy::System), None)
                .await?;
            if json {
                emit(json!({ "tool": "gallery-dl", "version": i.version, "path": i.exe }));
            } else {
                println!(
                    "gallery-dl {} verified and installed: {}",
                    i.version,
                    i.exe.display()
                );
            }
            Ok(())
        }
        Cmd::GalleryGet {
            url,
            output,
            limit,
            adapter,
        } => {
            use sdl_tools::video::State;
            if let Some(a) = adapter {
                sdl_tools::proc::set_route(sdl_engine::net::route_for(
                    &a,
                    &sdl_engine::net::adapters(),
                ));
            }
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            // A gallery-dl of the person's too old for SDL is passed over (#236), said plainly.
            let old = sdl_tools::gallery::chosen_too_old(&dir).map(|old| {
                format!(
                    "your gallery-dl {} ({}) is too old: SDL needs {} or newer",
                    old.version,
                    old.exe.display(),
                    sdl_tools::gallery::OLDEST
                )
            });
            let tool = sdl_tools::gallery::installed(&dir).ok_or_else(|| match &old {
                Some(why) => anyhow::anyhow!("{why}; run install-gallery-dl for SDL's own copy"),
                None => anyhow::anyhow!("gallery-dl is not installed: run install-gallery-dl"),
            })?;
            if let Some(why) = &old {
                eprintln!("{why}: using SDL's own copy, {}", tool.version);
            }
            if !sdl_tools::gallery::handles(&tool, &url)? {
                anyhow::bail!("gallery-dl can't read this address");
            }
            let name = sdl_tools::gallery::name_of(&url::Url::parse(&url)?);
            let folder = output.join(name);
            let ask = sdl_tools::gallery::Ask {
                limit,
                ..Default::default()
            };
            let job = sdl_tools::gallery::GalleryJob::start(
                &tool,
                &url,
                &folder,
                &ask,
                &Default::default(),
            )?;
            let p = loop {
                let p = job.progress();
                if p.state != State::Running {
                    break p;
                }
                if !json {
                    eprint!("\r{} bytes so far", p.downloaded);
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            };
            if !json {
                eprintln!();
            }
            for (_, e) in &p.events {
                eprintln!("{e}");
            }
            match p.state {
                State::Done(f) => {
                    if json {
                        emit(json!({ "folder": f, "bytes": p.downloaded }));
                    } else {
                        println!("saved into {}", f.display());
                    }
                    Ok(())
                }
                State::Failed(e) => anyhow::bail!(e),
                _ => anyhow::bail!("stopped"),
            }
        }
        Cmd::VideoInfo { url } => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let tool = sdl_tools::installed(&dir)
                .ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed (install-ytdlp)"))?;
            let v = match sdl_tools::resolve::look_up(&tool.exe, &url, &Default::default())? {
                sdl_tools::resolve::Looked::Video(v) => v,
                sdl_tools::resolve::Looked::List(l) => {
                    let size = l.total.map_or(String::new(), |n| format!(", {n} videos"));
                    if json {
                        emit(json!({ "list": l.title, "total": l.total }));
                    } else {
                        println!("{}: a list of videos{size}; see playlist-info", l.title);
                    }
                    return Ok(());
                }
            };
            let merge = sdl_tools::ffmpeg::installed(&dir).is_some();
            let choices = sdl_tools::resolve::choices(&v, merge);
            // The subtitles a person would be offered (the automatic ones: the spoken
            // language's and English).
            let subs = sdl_tools::resolve::sub_choices(&v, "en");
            if json {
                let choices: Vec<_> = choices
                    .iter()
                    .map(|c| json!({ "label": c.label, "format": c.selector, "size": c.size }))
                    .collect();
                let subs: Vec<_> = subs
                    .iter()
                    .map(|s| json!({ "code": s.code, "name": s.name, "automatic": s.automatic }))
                    .collect();
                emit(json!({ "title": v.title, "choices": choices, "subtitles": subs }));
                return Ok(());
            }
            println!("{}", v.title);
            for c in choices {
                let size = c
                    .size
                    .map_or(String::new(), |s| format!("  ~{} MB", s / 1_000_000));
                println!("  {}{size}    -f \"{}\"", c.label, c.selector);
            }
            if !subs.is_empty() {
                println!("subtitles:");
                for s in subs {
                    let auto = if s.automatic { "  --auto-subs" } else { "" };
                    println!("  {}    --subs {}{auto}", s.name, s.code);
                }
            }
            Ok(())
        }
        Cmd::PlaylistInfo { url, from, count } => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let tool = sdl_tools::installed(&dir)
                .ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed (install-ytdlp)"))?;
            let to = count.map(|c| from + c.max(1) - 1);
            let listing = sdl_tools::playlist::Listing::start(
                &tool.exe,
                &url,
                &Default::default(),
                from,
                to,
            )?;
            let mut seen = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let p = listing.progress();
                for e in listing.entries_from(seen) {
                    seen += 1;
                    if json {
                        emit(json!({
                            "index": e.index, "title": e.title, "url": e.url,
                            "duration": e.duration, "unavailable": e.unavailable,
                        }));
                    } else {
                        let len = e
                            .duration
                            .map_or("--:--".into(), sdl_tools::playlist::clock);
                        let gone = if e.unavailable { "  (unavailable)" } else { "" };
                        println!("{:>6}  {len:>8}  {}  {}{gone}", e.index, e.title, e.url);
                    }
                }
                if p.done {
                    if let Some(e) = p.error {
                        anyhow::bail!(e);
                    }
                    let total = p.total.map_or(String::new(), |t| format!(" of {t}"));
                    let capped = if p.capped { " (the most kept)" } else { "" };
                    if json {
                        emit(
                            json!({ "title": p.title, "listed": p.listed, "total": p.total, "capped": p.capped }),
                        );
                    } else {
                        eprintln!(
                            "{}: {} listed{total}{capped}",
                            p.title.as_deref().unwrap_or("the list"),
                            p.listed
                        );
                    }
                    return Ok(());
                }
            }
        }
        Cmd::PlaylistGet {
            url,
            format,
            output,
            from,
            count,
        } => {
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let tool = sdl_tools::installed(&dir)
                .ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed (install-ytdlp)"))?;
            let ffmpeg = sdl_tools::ffmpeg::installed(&dir).map(|f| f.exe);
            let to = count.map(|c| from + c.max(1) - 1);
            let listing = sdl_tools::playlist::Listing::start(
                &tool.exe,
                &url,
                &Default::default(),
                from,
                to,
            )?;
            while !listing.progress().done {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            let p = listing.progress();
            if let Some(e) = p.error {
                anyhow::bail!(e);
            }
            let entries: Vec<_> = listing
                .entries_from(0)
                .into_iter()
                .filter(|e| !e.unavailable)
                .collect();
            // A folder named after the list, as the window makes it.
            let folder = output.join(sdl_engine::naming::sanitize(
                p.title.as_deref().unwrap_or("playlist"),
            ));
            std::fs::create_dir_all(&folder)?;
            let ext = sdl_tools::resolve::mp3_quality(&format).map_or("mp4", |_| "mp3");
            let n = entries.len();
            let mut failed = 0;
            for (i, e) in entries.iter().enumerate() {
                let name = format!("{}.{ext}", sdl_engine::naming::sanitize(&e.title));
                let free = sdl_engine::naming::stem_destination(&folder, &name, |_| false);
                let stem = free
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "video".into());
                let job = sdl_tools::video::VideoJob::start_with_native(
                    &tool.exe,
                    &e.url,
                    &format,
                    &folder,
                    &stem,
                    None,
                    ffmpeg.as_deref(),
                    None,
                    &Default::default(),
                    &Default::default(),
                    Default::default(),
                    Some(video_engine()),
                )?;
                let state = loop {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    let s = job.progress().state;
                    if s != sdl_tools::video::State::Running {
                        break s;
                    }
                };
                match state {
                    sdl_tools::video::State::Done(f) => {
                        if json {
                            emit(json!({ "event": "done", "index": e.index, "path": f }));
                        } else {
                            println!("[{}/{n}] saved {}", i + 1, f.display());
                        }
                    }
                    other => {
                        failed += 1;
                        if json {
                            emit(
                                json!({ "event": "failed", "index": e.index, "error": format!("{other:?}") }),
                            );
                        } else {
                            println!("[{}/{n}] failed: {} ({other:?})", i + 1, e.title);
                        }
                    }
                }
            }
            if failed > 0 {
                anyhow::bail!("{failed} of {n} videos failed");
            }
            Ok(())
        }
        Cmd::TorrentCreate { path, output } => {
            let spawner = sdl_torrent::librqbit::spawn_utils::BlockingSpawner::new(1);
            let made = sdl_torrent::librqbit::create_torrent(
                &path,
                sdl_torrent::librqbit::CreateTorrentOptions {
                    name: None,
                    trackers: Vec::new(),
                    piece_length: None,
                },
                &spawner,
            )
            .await?;
            std::fs::write(&output, made.as_bytes()?)?;
            if json {
                emit(json!({ "info_hash": made.info_hash().as_string(), "path": output }));
            } else {
                println!("{}  {}", made.info_hash().as_string(), output.display());
            }
            Ok(())
        }
        Cmd::TorrentInfo { source } => {
            let (t, _dir) = torrents().await?;
            let m = t
                .metadata(&torrent_source(&source)?, Duration::from_secs(180), None)
                .await?;
            let files = m.files.iter().enumerate().filter(|(_, f)| !f.padding);
            if json {
                let files: Vec<_> = files
                    .map(|(i, f)| json!({ "index": i, "size": f.size, "path": f.path }))
                    .collect();
                emit(json!({
                    "name": m.name,
                    "info_hash": m.info_hash,
                    "size": m.total(),
                    "files": files,
                }));
            } else {
                println!("{}  {}  {} bytes", m.name, m.info_hash, m.total());
                for (i, f) in files {
                    println!("{i:>4}  {:>14}  {}", f.size, f.path.display());
                }
            }
            t.stop().await;
            Ok(())
        }
        Cmd::TorrentGet {
            source,
            output,
            files,
            seconds,
            use_existing,
        } => {
            let (t, _dir) = torrents().await?;
            let m = t
                .metadata(&torrent_source(&source)?, Duration::from_secs(180), None)
                .await?;
            // The app asks first; here, the flag says yes (#40).
            let there = m.existing_in(&output);
            if let (false, Some(first)) = (use_existing, there.first()) {
                t.stop().await;
                anyhow::bail!(
                    "files of the torrent are already there ({}, first: {}); add --use-existing \
                     to use them, or choose another folder with -o",
                    there.len(),
                    first.display()
                );
            }
            let folder = m.folder_in(&output);
            let hash = t
                .add(&m.torrent, &folder, files, m.peers.clone(), false)
                .await?;
            let started = std::time::Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                let s = t.stats(&hash)?;
                if json {
                    emit(json!({
                        "event": "progress",
                        "phase": format!("{:?}", s.phase),
                        "downloaded": s.done,
                        "size": s.total,
                        "speed": s.down_speed as u64,
                        "peers": s.peers_live,
                        "peers_seen": s.peers_seen,
                    }));
                } else {
                    eprint!(
                        "\r{:?} {} / {}  {:.0} KB/s  peers {}/{}      ",
                        s.phase,
                        s.done,
                        s.total,
                        s.down_speed / 1024.0,
                        s.peers_live,
                        s.peers_seen
                    );
                }
                if s.phase == sdl_torrent::Phase::Finished {
                    if json {
                        emit(json!({ "event": "done", "path": folder, "size": s.total }));
                    } else {
                        eprintln!();
                        println!("saved in {}", folder.display());
                    }
                    break;
                }
                if let Some(e) = s.error {
                    anyhow::bail!(e);
                }
                if seconds.is_some_and(|n| started.elapsed().as_secs() >= n) {
                    t.pause(&hash).await?;
                    let secs = started.elapsed().as_secs();
                    if json {
                        emit(json!({ "event": "stopped", "downloaded": s.done, "seconds": secs }));
                    } else {
                        eprintln!();
                        println!("stopped after {secs} s; {} bytes there", s.done);
                    }
                    break;
                }
            }
            t.stop().await;
            Ok(())
        }
        Cmd::VideoGet {
            url,
            format,
            output,
            subs,
            auto_subs,
            embed_subs,
            adapter,
        } => {
            if let Some(a) = adapter {
                sdl_tools::proc::set_route(sdl_engine::net::route_for(
                    &a,
                    &sdl_engine::net::adapters(),
                ));
            }
            let subs = subs_arg(&subs, auto_subs, embed_subs);
            let dir = sdl_tools::tools_dir().ok_or_else(|| anyhow::anyhow!("no data folder"))?;
            let tool = sdl_tools::installed(&dir)
                .ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed (install-ytdlp)"))?;
            let v = sdl_tools::resolve::resolve(&tool.exe, &url, &Default::default())?;
            // A stem no file in the folder has, whatever the extension: yt-dlp takes any
            // `<stem>.*` there as its own (#32). The extension only sizes the name.
            let ext = sdl_tools::resolve::audio_conversion(&format).map_or("mp4", |a| a.format);
            let name = format!("{}.{ext}", sdl_engine::naming::sanitize(&v.title));
            let free = sdl_engine::naming::stem_destination(&output, &name, |_| false);
            let stem = free
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "video".into());
            let ffmpeg = sdl_tools::ffmpeg::installed(&dir).map(|f| f.exe);
            let job = sdl_tools::video::VideoJob::start_with_native(
                &tool.exe,
                &url,
                &format,
                &output,
                &stem,
                None,
                ffmpeg.as_deref(),
                // No size shown here: the progress steadies itself (video::Meter).
                None,
                &Default::default(),
                &subs,
                Default::default(),
                Some(video_engine()),
            )?;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let p = job.progress();
                if json {
                    emit(json!({
                        "event": "progress",
                        "downloaded": p.downloaded,
                        "size": p.total,
                        "speed": p.speed as u64,
                    }));
                } else {
                    eprint!(
                        "\r{} / {}  {:.0} KB/s      ",
                        p.downloaded,
                        p.total.map_or("?".into(), |t| t.to_string()),
                        p.speed / 1024.0
                    );
                }
                match p.state {
                    sdl_tools::video::State::Running => {}
                    sdl_tools::video::State::Done(f) => {
                        // Subtitles the site refused: the video is saved all the same (#68).
                        let problems: Vec<(String, String, String, bool)> = p
                            .sub_problems
                            .iter()
                            .map(|s| {
                                let why = match &s.reason {
                                    sdl_tools::video::SubReason::TooManyRequests => {
                                        "the site refused (too many requests)".to_owned()
                                    }
                                    sdl_tools::video::SubReason::Other(w) => w.clone(),
                                };
                                (s.code.clone(), s.name.clone(), why, s.beside)
                            })
                            .collect();
                        if json {
                            let problems: Vec<_> = problems
                                .iter()
                                .map(|(code, name, why, beside)| {
                                    json!({ "code": code, "name": name, "reason": why, "beside": beside })
                                })
                                .collect();
                            emit(json!({
                                "event": "done",
                                "path": f,
                                "subtitles": p.side_files,
                                "subtitle_problems": problems,
                            }));
                        } else {
                            eprintln!();
                            println!("saved {}", f.display());
                            for s in &p.side_files {
                                println!("saved {}", s.display());
                            }
                            for (code, name, why, beside) in problems {
                                if beside {
                                    println!(
                                        "subtitles in {name} ({code}) came on a second try: beside the video, not in it"
                                    );
                                } else {
                                    println!(
                                        "subtitles in {name} ({code}) couldn't be downloaded: {why}"
                                    );
                                }
                            }
                        }
                        return Ok(());
                    }
                    other => anyhow::bail!("{other:?}"),
                }
            }
        }
        Cmd::Status => ask(sdl_ipc::Command {
            query: Some("list".into()),
            ..Default::default()
        }),
        Cmd::Pause { ids } => act("pause", ids),
        Cmd::Start { ids } => act("start", ids),
        Cmd::Remove { ids } => act("remove", ids),
        Cmd::Delete { ids } => act("delete", ids),
        Cmd::Pair => pair(),
        Cmd::Api { state } => ask(sdl_ipc::Command {
            api: Some(state == "on"),
            ..Default::default()
        }),
        Cmd::Resume {
            state,
            connections,
            headers,
            checksum,
            direct,
            ed2k,
        } => {
            // Through the account its address goes through (#44): the link a service gave
            // expires, and the service gives a new one.
            let mut headers = parse_headers(&headers)?;
            let default_count = connections.unwrap_or_else(|| Options::default().max_connections);
            let mut opts = match sdl_engine::state::ResumeState::load(&state) {
                Ok(saved) => {
                    let mut options = opts(default_count);
                    site_settings(&saved.url, connections, &mut headers, &mut options)?;
                    if saved.url.scheme() == "ed2k" {
                        options.ed2k = ed2k.options();
                        if saved.uses_shared_ed2k() {
                            options.ed2k_session = sdl_tools::kelpie::session_dir().map(|folder| {
                                sdl_engine::Ed2kSession::new(
                                    folder,
                                    &tokio::runtime::Handle::current(),
                                )
                            });
                        }
                    }
                    through_account(accounts, &saved.url, direct, options, json).await?
                }
                // Download::resume says what is wrong with it.
                Err(_) => opts(default_count),
            };
            opts.checksum = checksum;
            let session = opts.ed2k_session.clone();
            let dl = Download::resume(state, headers, opts)?;
            let result = watch(dl, json).await;
            if let Some(session) = session {
                session.shutdown().await;
            }
            result
        }
    }
}

/// `video-get --subs` (#68): "none" (or nothing), "all", or language codes separated by commas.
fn subs_arg(langs: &str, automatic: bool, embed: bool) -> sdl_tools::video::Subs {
    let langs: Vec<String> = langs
        .split(',')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("none"))
        .map(|l| {
            if l.eq_ignore_ascii_case(sdl_tools::video::ALL_UPLOADERS) {
                sdl_tools::video::ALL_UPLOADERS.to_owned()
            } else {
                l.to_owned()
            }
        })
        .collect();
    sdl_tools::video::Subs {
        langs,
        automatic,
        embed,
    }
}

fn site_settings(
    url: &url::Url,
    count: Option<u32>,
    headers: &mut HeaderMap,
    options: &mut Options,
) -> anyhow::Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        return Ok(());
    }
    let Some(dir) = sdl_ipc::data_dir() else {
        return Ok(());
    };
    let file = match std::fs::File::open(dir.join("downloads.json")) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    apply_site_settings(file, url, count, headers, options)
}

fn apply_site_settings(
    file: std::fs::File,
    url: &url::Url,
    count: Option<u32>,
    headers: &mut HeaderMap,
    options: &mut Options,
) -> anyhow::Result<()> {
    // Skip the download list while decoding, even for a large history.
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct ConnectionSettings {
        site_rules: Vec<sdl_engine::siterules::SiteRule>,
        many_connections: bool,
    }
    #[derive(serde::Deserialize)]
    struct Store {
        #[serde(default)]
        settings: ConnectionSettings,
    }
    let store: Store = serde_json::from_reader(std::io::BufReader::new(file))?;
    let mut rule = sdl_engine::siterules::for_url(&store.settings.site_rules, url);
    rule.headers
        .retain(|(n, _)| !headers.contains_key(n.as_str()));
    if headers.contains_key("user-agent") {
        rule.user_agent.clear();
    }
    if count.is_some() {
        rule.connections = None;
    }
    rule.validate().map_err(anyhow::Error::msg)?;
    let limit = if store.settings.many_connections {
        MAX_CONNECTIONS_UNLOCKED
    } else {
        sdl_engine::download::MAX_CONNECTIONS
    };
    rule.apply(headers, options, limit);
    Ok(())
}

fn opts(connections: u32) -> Options {
    Options {
        max_connections: connections,
        github_mirror_bases: sdl_engine::download::github_mirror_bases_from_env(),
        ..Options::default()
    }
}

fn video_engine() -> (tokio::runtime::Handle, Options) {
    (
        tokio::runtime::Handle::current(),
        Options {
            route: sdl_tools::proc::route(),
            proxy: sdl_engine::Proxy::System,
            ..Options::default()
        },
    )
}

/// `--dns`: see [`Cmd::Get`].
fn parse_dns(s: &str) -> Result<sdl_engine::DnsChoice, String> {
    use sdl_engine::DnsChoice;
    use sdl_engine::dns::{Dns, Mode, Preset, parse_servers};
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("system") {
        return Ok(DnsChoice::default());
    }
    if s.starts_with("https://") {
        return Ok(DnsChoice {
            dns: Dns::Https {
                url: s.to_owned(),
                bootstrap: Vec::new(),
            },
            fallback: false,
            label: s.to_owned(),
        });
    }
    if let Some((id, how)) = s.rsplit_once('-')
        && let Some(p) = Preset::by_id(&id.to_ascii_lowercase())
    {
        let mode = match how.to_ascii_lowercase().as_str() {
            "plain" => Mode::Plain,
            "tls" => Mode::Tls,
            "https" => Mode::Https,
            _ => return Err(format!("`{how}`: plain, tls or https")),
        };
        if !p.offers(mode) {
            return Err(format!("{} isn't offered as {how}", p.name));
        }
        return Ok(p.choice(mode, "", false, format!("{} ({how})", p.name)));
    }
    let servers = parse_servers(s, 53).map_err(|bad| {
        format!("`{bad}`: not a DNS server's address, a service or an https:// address")
    })?;
    Ok(DnsChoice {
        dns: Dns::Plain(servers),
        fallback: false,
        label: s.to_owned(),
    })
}

fn parse_checksum(s: &str) -> Result<sdl_engine::verify::Hash, String> {
    sdl_engine::verify::Hash::parse(s)
        .ok_or_else(|| "not a checksum (hex MD5, SHA-1, SHA-256, SHA-512 or CRC32)".into())
}

fn parse_headers(raw: &[String]) -> anyhow::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for h in raw {
        let (k, v) = h
            .split_once(':')
            .with_context(|| format!("header `{h}` needs `Name: value`"))?;
        headers.insert(
            HeaderName::try_from(k.trim())?,
            HeaderValue::try_from(v.trim())?,
        );
    }
    Ok(headers)
}

/// Print progress until the download ends; Ctrl+C pauses it (state is saved). `json`: one
/// `progress` line per tick, then `done` or `paused`.
async fn watch(dl: Download, json: bool) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut last = (Instant::now(), 0u64);
    let mut speed = 0.0;
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = tokio::signal::ctrl_c() => {
                dl.cancel();
                if !json {
                    println!("\npausing…");
                }
            }
        }
        let s = dl.snapshot();
        let dt = last.0.elapsed().as_secs_f64().max(1e-3);
        let inst = s.downloaded.saturating_sub(last.1) as f64 / dt;
        speed = if speed == 0.0 {
            inst
        } else {
            0.7 * speed + 0.3 * inst
        };
        last = (Instant::now(), s.downloaded);
        let active = s
            .connections
            .iter()
            .filter(|c| matches!(c.status, ConnStatus::Receiving))
            .count();
        if json {
            emit(json!({
                "event": "progress",
                "downloaded": s.downloaded,
                "size": s.size,
                "speed": speed as u64,
                "connections": active,
                "segments": s.segments.len(),
            }));
        } else {
            let pct = s.size.map_or(String::new(), |t| {
                format!("{:5.1}% ", 100.0 * s.downloaded as f64 / t.max(1) as f64)
            });
            print!(
                "\r{pct}{} / {}  {}/s  conns {active}  segs {}   ",
                mb(s.downloaded),
                s.size.map_or("?".into(), mb),
                mb(speed as u64),
                s.segments.len()
            );
            std::io::stdout().flush().ok();
        }
        if !matches!(
            s.state,
            State::Probing | State::Downloading | State::Completing
        ) {
            break;
        }
    }
    if !json {
        println!();
    }
    let file = dl.snapshot().file;
    match dl.wait().await {
        Ok(out) => {
            let secs = started.elapsed().as_secs_f64();
            if json {
                emit(
                    json!({ "event": "done", "path": out.path, "size": out.size, "seconds": secs }),
                );
            } else {
                println!(
                    "saved {} ({}) in {secs:.1}s",
                    out.path.display(),
                    mb(out.size)
                );
            }
            Ok(())
        }
        Err(sdl_engine::Error::Cancelled) => {
            let state = file.map(|f| sdl_engine::state::state_path(&f));
            if json {
                emit(json!({ "event": "paused", "state": state }));
            } else if let Some(state) = state {
                println!(
                    "paused. continue with:\n  {NAME} resume \"{}\"",
                    state.display()
                );
            }
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn mb(b: u64) -> String {
    format!("{:.2} MB", b as f64 / (1 << 20) as f64)
}

/// A throwaway torrent session for the command line (its own state folder, nothing kept).
async fn torrents() -> anyhow::Result<(sdl_torrent::Torrents, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let t = sdl_torrent::Torrents::start(sdl_torrent::Config::new(dir.path().to_owned())).await?;
    Ok((t, dir))
}

fn torrent_source(s: &str) -> anyhow::Result<sdl_torrent::Source> {
    match sdl_torrent::Source::magnet(s) {
        Some(m) => Ok(m),
        None => Ok(sdl_torrent::Source::File(sdl_torrent::read_file(
            std::path::Path::new(s),
        )?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service that takes `hoster.test` only, or (`broken`) can't say which hosts it takes.
    #[derive(Debug)]
    struct Service;

    impl sdl_engine::Unlocker for Service {
        fn name(&self) -> &str {
            "Fake-Debrid"
        }

        fn unlock<'a>(
            &'a self,
            _: &'a url::Url,
            _: &'a (dyn Fn(String) + Send + Sync),
            _: &'a tokio_util::sync::CancellationToken,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<Option<sdl_engine::Unlocked>, sdl_engine::ServiceFault>,
                    > + Send
                    + 'a,
            >,
        > {
            Box::pin(async { Ok(None) })
        }
    }

    struct Fake {
        broken: bool,
    }

    impl Accounts for Fake {
        fn unlocker<'a>(&'a self, url: &'a url::Url, _: &'a Options) -> Unlocking<'a> {
            Box::pin(async move {
                if self.broken {
                    return Err("Fake-Debrid didn't say".into());
                }
                Ok((url.host_str() == Some("hoster.test")).then(|| {
                    std::sync::Arc::new(Service) as std::sync::Arc<dyn sdl_engine::Unlocker>
                }))
            })
        }
    }

    #[tokio::test]
    async fn downloads_go_through_the_apps_accounts_unless_direct() {
        let host: url::Url = "http://hoster.test/file/1".parse().unwrap();
        let other: url::Url = "http://example.test/a.zip".parse().unwrap();
        let fake = Fake { broken: false };
        let via = |u, direct, a: Option<&'static Fake>| {
            let u: &url::Url = u;
            let u = u.clone();
            async move {
                through_account(a.map(|a| a as &dyn Accounts), &u, direct, opts(1), true)
                    .await
                    .unwrap()
                    .unlocker
                    .map(|u| u.name().to_owned())
            }
        };
        let fake: &'static Fake = Box::leak(Box::new(fake));
        assert_eq!(
            via(&host, false, Some(fake)).await.as_deref(),
            Some("Fake-Debrid")
        );
        // --direct, another host, no accounts (the plain library), a service that can't say.
        assert_eq!(via(&host, true, Some(fake)).await, None);
        assert_eq!(via(&other, false, Some(fake)).await, None);
        assert_eq!(via(&host, false, None).await, None);
        let broken: &'static Fake = Box::leak(Box::new(Fake { broken: true }));
        assert_eq!(via(&host, false, Some(broken)).await, None);
    }

    #[test]
    fn site_rules_respect_explicit_cli_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("downloads.json");
        std::fs::write(&path, r#"{"items":[{}],"settings":{"site_rules":[{"site":"*.example.org","user_agent":"Site","connections":2,"headers":[["X-Test","site"]]}]}}"#).unwrap();
        let url = url::Url::parse("https://a.example.org/file").unwrap();
        let mut headers = HeaderMap::new();
        let mut options = opts(8);
        apply_site_settings(
            std::fs::File::open(&path).unwrap(),
            &url,
            None,
            &mut headers,
            &mut options,
        )
        .unwrap();
        assert_eq!(headers["user-agent"], "Site");
        assert_eq!(headers["x-test"], "site");
        assert_eq!(options.max_connections, 2);
        let mut options = opts(4);
        let mut headers = parse_headers(&["user-agent: CLI".into(), "x-test: own".into()]).unwrap();
        apply_site_settings(
            std::fs::File::open(&path).unwrap(),
            &url,
            Some(4),
            &mut headers,
            &mut options,
        )
        .unwrap();
        assert_eq!(headers["user-agent"], "CLI");
        assert_eq!(headers["x-test"], "own");
        assert_eq!(options.max_connections, 4);
    }

    #[test]
    fn spotify_audio_sources() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["sdl", "music"].into_iter().chain(args.iter().copied()))
        };
        for name in ["convert", "meta", "download"] {
            assert!(parse(&[name, "tracks.json", "--source", "local"]).is_ok());
            assert_eq!(parse(&[name, "tracks.json"]).is_ok(), name == "download");
        }
        assert!(
            parse(&[
                "download",
                "tracks.json",
                "--source",
                "local",
                "--audio",
                "youtube-music"
            ])
            .is_err()
        );
        let cli = parse(&[
            "download",
            "track.json",
            "--audio",
            "youtube-music",
            "--search-query",
            "{artist} {title}",
            "--only-verified-results",
            "--dont-filter-results",
        ])
        .unwrap();
        let Cmd::Music {
            action: Music::Download(args),
            ..
        } = cli.cmd
        else {
            panic!("Expected download")
        };
        assert!(args.source.is_none());
        assert_eq!(args.providers, ["youtube-music"]);
        assert!(args.only_verified_results && args.dont_filter_results);
        assert_eq!(args.search_query.as_deref(), Some("{artist} {title}"));
        let cli = parse(&[
            "fetch",
            "track.json",
            "--url",
            "https://example.org/audio",
            "--cookie-file",
            "jar.txt",
            "--proxy",
            "http://localhost:8080",
            "--sponsor-block",
            "--yt-dlp-args",
            "--user-agent 'Example App'",
            "--format",
            "opus",
        ])
        .unwrap();
        let Cmd::Music {
            action: Music::Fetch(args),
            ..
        } = cli.cmd
        else {
            panic!("Expected fetch")
        };
        assert!(args.transfer.sponsor_block);
        assert_eq!(args.transfer.cookie_file, Some(PathBuf::from("jar.txt")));
        assert_eq!(
            args.transfer.proxy.as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(args.transfer.yt_dlp_args, "--user-agent 'Example App'");
        assert_eq!(args.audio.format.as_deref(), Some("opus"));
    }

    #[test]
    fn spotify_download_default() {
        let cli = Cli::try_parse_from([
            "sdl",
            "music",
            "download",
            "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp",
        ])
        .unwrap();
        let Cmd::Music {
            action: Music::Download(args),
            ..
        } = cli.cmd
        else {
            panic!("Expected download")
        };
        assert_eq!(args.providers, ["youtube-music"]);
        assert_eq!(args.audio.output, "{artists} - {title}.{output-ext}");
        assert!(args.source.is_none());
    }

    #[tokio::test]
    #[ignore = "requires installed yt-dlp, FFmpeg and FFprobe, uses only generated silence on loopback"]
    async fn spotify_download_batch() -> anyhow::Result<()> {
        use std::fs;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let tools = sdl_tools::tools_dir().unwrap();
        let ff = sdl_tools::ffmpeg::installed(&tools).unwrap();
        let wav = dir.join("silence.wav");
        let mut generate = std::process::Command::new(&ff.exe);
        generate
            .args(["-f", "lavfi", "-i", "anullsrc", "-t", "0.4"])
            .arg(&wav);
        sdl_tools::proc::output(generate, "ffmpeg", Duration::from_secs(10))?;
        let bytes = std::sync::Arc::new(fs::read(wav)?);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/silence.wav", listener.local_addr()?);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let bytes = bytes.clone();
                tokio::spawn(async move {
                    let mut buf = [0; 4096];
                    let n = stream.read(&mut buf).await?;
                    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).as_bytes()).await?;
                    if !buf[..n].starts_with(b"HEAD ") {
                        stream.write_all(&bytes).await?;
                    }
                    Ok::<_, std::io::Error>(())
                });
            }
        });
        let track = |id: u8, name: &str, source: &str| {
            json!({
                "name":name, "artists":["Example"], "explicit":false,
                "url":format!("https://open.spotify.com/track/{id:022}"),"download_url":source
            })
        };
        let input = dir.join("batch.spotdl");
        let archive = dir.join("done.txt");
        let playlist = dir.join("saved.m3u");
        let existing = dir.join("Example - Existing.mp3");
        fs::write(&existing, b"original")?;
        let mut good = track(3, "Silence", &url);
        good["lyrics"] = json!("[00:00.00]Test annotation");
        fs::write(
            &input,
            json!([
                track(1, "Failed", "file:///invalid"),
                track(2, "Existing", "file:///invalid"),
                good,
                track(4, "silence", "file:///invalid")
            ])
            .to_string(),
        )?;
        let cli = Cli::try_parse_from([
            "sdl",
            "music",
            "download",
            input.to_str().unwrap(),
            "--directory",
            dir.to_str().unwrap(),
            "--archive",
            archive.to_str().unwrap(),
            "--m3u",
            playlist.to_str().unwrap(),
            "--generate-lrc",
            "--skip-album-art",
            "--ffmpeg-args",
            "-ar 32000 -ac 1",
            "--threads",
            "2",
            "--bitrate",
            "auto",
            "--json",
        ])?;
        let result =
            tokio::time::timeout(Duration::from_secs(60), run(cli.cmd, cli.json, None)).await?;
        server.abort();
        assert_eq!(result.unwrap_err().to_string(), "1 track(s) failed");
        assert_eq!(fs::read(&existing)?, b"original");
        let saved = dir.join("Example - Silence.mp3");
        assert_eq!(
            fs::read_to_string(saved.with_extension("lrc"))?.trim(),
            "[00:00.00]Test annotation"
        );
        assert_eq!(fs::read_to_string(archive)?.trim(), good["url"]);
        assert_eq!(
            fs::read_to_string(playlist)?.lines().collect::<Vec<_>>(),
            ["#EXTM3U", saved.to_str().unwrap()]
        );
        let mut probe = std::process::Command::new(
            ff.exe
                .with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX)),
        );
        probe
            .args([
                "-v",
                "error",
                "-show_entries",
                "format_tags=title,artist:stream=codec_name,sample_rate,channels",
                "-of",
                "json",
            ])
            .arg(saved);
        let info: serde_json::Value = serde_json::from_slice(&sdl_tools::proc::output(
            probe,
            "ffprobe",
            Duration::from_secs(10),
        )?)?;
        assert_eq!(info["streams"][0]["codec_name"], "mp3");
        assert_eq!(info["streams"][0]["sample_rate"], "32000");
        assert_eq!(info["streams"][0]["channels"], 1);
        assert_eq!(info["format"]["tags"]["title"], "Silence");
        assert_eq!(info["format"]["tags"]["artist"], "Example");
        Ok(())
    }

    #[test]
    fn spotify_match_modes() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["sdl", "music", "match", "track.json"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&["youtube-music", "saved.json", "--isrc"]).is_ok());
        assert!(
            parse(&[
                "--audio",
                "youtube-music",
                "--search-query",
                "{title}",
                "--json"
            ])
            .is_ok()
        );
        assert!(parse(&["youtube-music"]).is_err());
        assert!(parse(&["--audio", "youtube-music", "--isrc"]).is_err());
        assert!(parse(&["youtube-music", "saved.json", "--audio", "youtube-music"]).is_err());
    }

    #[tokio::test]
    #[ignore = "requires live YouTube Music access"]
    async fn spotify_live_match() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("track.json");
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../music/tests/fixtures/reference.json"))
                .unwrap();
        std::fs::write(&input, json!([data["searches"][0]["song"]]).to_string()).unwrap();
        let cli = Cli::try_parse_from([
            "sdl",
            "music",
            "match",
            input.to_str().unwrap(),
            "--audio",
            "youtube-music",
            "--json",
        ])
        .unwrap();
        run(cli.cmd, cli.json, None).await.unwrap();
    }

    #[tokio::test]
    async fn spotify_saved_match() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("track.json");
        let file = dir.path().join("results.json");
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../music/tests/fixtures/reference.json"))
                .unwrap();
        let case = &data["searches"][2];
        std::fs::write(&input, json!([case["song"]]).to_string()).unwrap();
        std::fs::write(&file, case["rows"].to_string()).unwrap();
        let cli = Cli::try_parse_from([
            "sdl",
            "music",
            "match",
            input.to_str().unwrap(),
            "youtube-music",
            file.to_str().unwrap(),
            "--json",
        ])
        .unwrap();
        run(cli.cmd, cli.json, None).await.unwrap();
    }

    #[test]
    fn spotify_cli_flags() {
        let cli = Cli::try_parse_from([
            "sdl",
            "music",
            "save",
            "link",
            "--skip-explicit",
            "--save-file",
            "tracks.json",
            "--json",
        ])
        .unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.cmd,
            Cmd::Music {
                action: Music::Save {
                    skip_explicit: true,
                    ..
                },
                ..
            }
        ));
        assert!(Cli::try_parse_from(["sdl", "music", "save", "link"]).is_err());
        assert!(Cli::try_parse_from(["sdl", "music", "url", "link"]).is_ok());
    }

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_launcher_flag_starts_the_command_line() {
        let l = launched(args(&["sdl", "--cli", "get", "x"])).unwrap();
        assert_eq!((l.launcher, l.args), (None, args(&["get", "x"])));
        let l = launched(args(&["sdl", "--cli=42", "status"])).unwrap();
        assert_eq!((l.launcher, l.args), (Some(42), args(&["status"])));
        // The app's own command line, and look-alikes, start the app.
        assert!(launched(args(&["sdl"])).is_none());
        assert!(launched(args(&["sdl", "/d", "--cli"])).is_none());
        assert!(launched(args(&["sdl", "--cli=x"])).is_none());
        assert!(launched(args(&["sdl", "--client"])).is_none());
        // A link named as the launcher (Linux and macOS).
        let named = launched(args(&["/usr/bin/swoopdl-cli", "status"]));
        assert_eq!(named.is_some(), cfg!(unix));
    }
}
