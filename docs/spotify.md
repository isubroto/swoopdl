# Spotify catalogs and audio

`music download` uses Spotify metadata to find and download audio from the selected providers.
Downloading may violate [YouTube's terms](https://www.youtube.com/t/terms) or [Spotify's terms](https://www.spotify.com/legal/end-user-agreement/).
Depending on the content and your location, downloading may also infringe copyright. Only download material you have permission to use.

Local lookups use Spotify’s public web player by default. Guest sessions stay in memory. Playlist and album lookups follow pages and check the reported total before export. Spotify can change the web player or restrict public results. Public artist results cover releases shown by the player. Remote automation still uses public embeds only.

```text
swoopdl-cli music url "artist song"
swoopdl-cli music url "search:artist song" --max-retries 2
swoopdl-cli music save "artist:artist name" --album-type album --ignore-albums deluxe,remix --output albums.spotdl
swoopdl-cli music url "playlist:playlist name" --skip-explicit
swoopdl-cli music url "album:album name"
swoopdl-cli music url saved --user-auth --client-id CLIENT_ID --use-cache-file
```

Plain text selects the first track. `search:` returns up to ten. The other search prefixes select the first matching collection or artist. Spotify links, spotify.link redirects, Spotify URIs and public user profiles are accepted. `--fetch-albums` adds missing tracks from referenced albums. `--ignore-albums` excludes case-insensitive title substrings. `--album-type` accepts `album`, `single` or `compilation`.

YouTube Music watch links and playlists can supply titles for Spotify searches. Quote paired links such as `"MEDIA_URL|SPOTIFY_TRACK_URL"` to preserve the pipe. Single tracks accept YouTube, SoundCloud and Bandcamp sources. YouTube playlists and album lists pair with Spotify playlists and albums of the same length, in order. Review matches before using them.

### Official access

`--use-official-api` requires credentials. Supplying credentials also selects the official API. Authentication failures stop the request. For public API calls, supply `--client-id` with `--client-secret`. For a user token, use `SDL_SPOTIFY_TOKEN` or `--auth-token`. Command-line secrets may appear in shell history or process listings.

For browser login register `http://127.0.0.1:8888/callback` as the app redirect URI. Use `--user-auth --client-id CLIENT_ID`. Add `--headless` to print the login link and open it manually on the same machine. User sources include `saved`, `all-user-playlists` (owned), `all-saved-playlists` (followed), `all-user-followed-artists` and `all-user-saved-albums`.

Caching is opt-in. `--use-cache-file` saves individual track lookups under `.swoopdl-spotify.tracks`. Cached metadata may become stale. Collections are fetched fresh. With credentials, the app stores a random keychain reference in `.swoopdl-spotify`. `--cache-path PATH` selects another reference file and changes the metadata directory to `PATH.tracks`. Secrets stay in the system keychain. Reuse the same client ID and cache options for subsequent logins. Use `--use-official-api` to select a previously cached direct token. `--no-cache` disables persistent caching. Remote automation never uses CLI credentials.

## Music configuration and tools

Music settings are opt-in. Generate a file once, edit the JSON, then select it on each command.

```text
swoopdl-cli music --generate-config
swoopdl-cli music download library.spotdl --config
swoopdl-cli music --generate-config local.json
swoopdl-cli music --config=local.json download library.spotdl --threads 2
swoopdl-cli music convert track.json --source own.wav --ffmpeg "/path/to/ffmpeg"
swoopdl-cli music --download-ffmpeg
swoopdl-cli music --download-deno
swoopdl-cli music --check-for-updates
swoopdl-cli music --version
```

The default file is `music/config.json` under Swoopdl’s data folder. Use `--config=PATH` for a different file. Generation refuses to overwrite existing files. Only load trusted files. Paths resolve from the current working directory. Existing commands without `--config` retain their defaults.

Use a flat JSON object up to 1 MiB with snake_case option names. For example, `{"format":"flac","threads":2,"audio_providers":["youtube-music","youtube"],"filter_results":true}`. Explicit arguments take precedence. Only settings applicable to the command are used. Supply required inputs, local sources and export destinations on the command line. The `output` setting is a filename template for audio jobs. A false `filter_results` selects `--dont-filter-results`. Null entries and empty lists leave defaults unchanged.

The generated template lists accepted settings. Credentials, client IDs, user authentication, proxies, cookie files, cache paths, web options and `load_config` from spotDL are ignored. Supply them through the supported CLI or keychain options. Unknown non-null keys are rejected. A custom executable path requires explicit `--ffmpeg`. The value `ffmpeg` uses normal app discovery. An explicit path is checked with `-version` and applies only to the current job. Choose an executable you trust.

`--download-ffmpeg` uses the existing `install-ffmpeg` command and platform rules. `--download-deno` installs Deno 2.9.10 from a pinned SHA-256 archive on Windows, Linux or macOS for x86-64 or ARM64. The managed runtime is a fallback for yt-dlp. Existing system runtimes take precedence. Neither installer changes the system PATH.

`--log-level DEBUG` prints command start and completion to stderr. `INFO` prints completion. Higher thresholds suppress these diagnostics. Errors and normal results keep their usual channels. `--log-format` accepts `{level}`, `{message}`, `%(levelname)s` and `%(message)s`. `--profile` reports elapsed milliseconds on stderr. `--simple-tui` selects the existing line-oriented output. `--check-for-updates` queries the desktop release feed without installing an update. `--version` reports the Swoopdl version.

### spotDL option coverage

| Status | Options | Swoopdl behavior |
| --- | --- | --- |
| Supported | `--config`, `--generate-config` | Explicit music settings |
| Supported | `--audio`, `--search-query`, `--only-verified-results`, `--dont-filter-results` | Provider matching |
| Supported | `--user-auth`, `--client-id`, `--client-secret`, `--auth-token`, `--headless`, `--max-retries`, `--use-official-api` | Spotify access |
| Mapped | `--cache-path`, `--no-cache`, `--use-cache-file` | Keychain references and track metadata cache |
| Supported | `--album-type`, `--fetch-albums`, `--ignore-albums`, `--skip-explicit`, `--playlist-numbering`, `--playlist-retain-track-cover` | Catalog filtering and tags |
| Supported | `--format`, `--bitrate`, `--threads`, `--output`, `--id3-separator`, `--lyrics`, `--genius-access-token`, `--generate-lrc`, `--skip-album-art`, `--force-update-metadata`, `--ytm-data` | Audio and metadata options |
| Supported | `--cookie-file`, `--proxy`, `--sponsor-block` | Provider transfers |
| Mapped | `--ffmpeg-args`, `--yt-dlp-args` | Validated argument subsets |
| Mapped | `--ffmpeg`, `--download-ffmpeg`, `--download-deno` | Per-job FFmpeg path and managed installers |
| Supported | `--create-skip-file`, `--respect-skip-file`, `--print-errors`, `--save-errors`, `--preload`, `--add-unavailable` | Library jobs |
| Mapped | `--scan-for-songs`, `--detect-formats`, `--overwrite`, `--redownload`, `--restrict`, `--max-filename-length` | Local library safeguards and UTF-8 filename limits |
| Mapped | `--m3u`, `--archive`, `--save-file` | Fresh playlists, URL archive and catalog exports |
| Mapped | `--sync-without-deleting`, `--sync-remove-lrc` | Explicit ownership-checked sync changes |
| Mapped | `--log-level`, `--log-format`, `--simple-tui`, `--profile`, `--check-for-updates`, `--version`, `-v` | Swoopdl diagnostics, release feed and version |
| Unsupported | `--host`, `--port`, `--keep-alive`, `--enable-tls`, `--key-file`, `--cert-file`, `--ca-file`, `--allowed-origins`, `--keep-sessions`, `--web-use-output-dir` | spotDL web server options have no music CLI equivalent |

## Local provider files

Use `music inspect` with a saved JSON response. It prints one row per recognized item, preserves source order and skips malformed entries. With `--json`, each line includes the provider, result ID, title, author, artists, duration in seconds, album, views, explicit flag and verification status when available.

| Provider | Accepted JSON |
| --- | --- |
| `youtube-music` | Result array or a `results` array |
| `youtube` | Array or an object with `entries` |
| `soundcloud` | Track array or a `collection` array |
| `bandcamp` | Track detail object, array or a `results` array |
| `piped` | Stream entries in an array or under `items`. A `filter` of `music_songs` marks song results |
| `sliderkz` | Array or entries under the empty key in `audios` |

Use `music lyrics` with a saved HTML file from `genius`, `azlyrics` or `musixmatch`. The `synced` reader accepts LRC or a JSON object with a `syncedLyrics` string. Both commands read local files only. They do not contact providers or retrieve recordings.

```text
swoopdl-cli music inspect youtube-music results.json --json
swoopdl-cli music lyrics genius saved-page.html
swoopdl-cli music lyrics synced lines.lrc --json
```

## Offline catalogs

Drop a local `.spotdl` file on the desktop window and choose **Load tracks**. The CLI accepts local JSON track arrays and `.spotdl` track arrays or sync snapshots. Local files need no Spotify token. The importer reads saved tracks without running embedded queries.

```text
swoopdl-cli music url library.spotdl --spotify-only --json
swoopdl-cli music save library.spotdl --output links.m3u8 --skip-explicit --archive exported.txt
swoopdl-cli music save tracks.json --save-file library.spotdl
```

An archive is a dedicated text file containing one Spotify track URL per line. An export preserves duplicates within a batch. Swoopdl appends unique URLs after the export succeeds. When all tracks already appear in the archive, it creates no output. Keep the archive separate from the catalog and output.

Use a new output name for each CLI export. The desktop save dialog also accepts `.spotdl` and `.m3u` extensions. Catalog files may contain private fields from their source. Review before sharing. Missing numeric fields in Python-compatible exports default to zero. Unknown fields survive import and export but may be rejected by other readers.

## Audio links and saved matches

`music url` prints matched audio URLs in track order. A saved HTTP or HTTPS `download_url` takes precedence. For fresh matches use the same `--audio`, `--search-query`, `--only-verified-results` and `--dont-filter-results` options as `music match`. JSON results include `url` and `spotify_url`. Use `--spotify-only` for the previous Spotify links or full catalog rows in JSON. This also keeps local catalogs offline.

```text
swoopdl-cli music save input.json --preload --audio youtube-music,youtube --save-file matched.spotdl
swoopdl-cli music url matched.spotdl
swoopdl-cli music url matched.spotdl --spotify-only
```

Preload resolves all matches before publishing a catalog. A missing match stops publication. Use a private catalog for URLs containing access parameters. Saved links can expire.

## Spotify API and snapshots

```text
swoopdl-cli music sync https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --previous library.spotdl --output current.spotdl
```

Sync compares track URLs and writes a new snapshot containing the current list. It reports the count of new entries and leaves the previous snapshot intact. Omit `--previous` on the first run.

For authenticated access, start Swoopdl with a valid Spotify Web API user access token in the process environment variable `SDL_SPOTIFY_TOKEN`. Use a session scoped to Swoopdl. Child processes can inherit environment variables. Keep the token out of commands, configuration files and screenshots. Restart with a fresh token after it expires.

Paste an open.spotify.com track, album or playlist URL in Add URL, or drop the link on the main window. Choose **Load tracks**, review the selection, then choose **Save selected tracks...**. Skip explicit tracks excludes them from the export. The file extension controls the format.

```text
swoopdl-cli music url https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --json
swoopdl-cli music save https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --output tracks.json --skip-explicit
```

JSON contains the track name, artists, explicit flag and Spotify URL. M3U8 contains Spotify page links, which require Spotify to play. Neither format contains audio. CLI exports require new names. The desktop picker can replace an existing export after confirmation. Cancel during lookup to discard the results. A failed page stops the export. Large lists need memory proportional to the track count.

Access depends on the token and Spotify's playlist permissions. Episodes, unavailable null entries and local files are omitted. Spotify lookups retrieve metadata only. Respect provider terms and copyright when using music services.


## Find tracks

An authenticated artist link lists tracks from the artist’s albums. Album lookup requests full track details for missing album fields and ISRC.

Saved tracks require the `user-library-read` scope.

```text
swoopdl-cli music url "search:artist title" --json
swoopdl-cli music save saved --output saved.spotdl
swoopdl-cli music match track.json youtube-music candidates.json --only-verified-results --json
swoopdl-cli music match track.json --audio youtube-music --json
swoopdl-cli music match track.json --audio youtube-music --search-query "{artist} - {title} live"
```

`match` takes a single track with duration. Supplying a provider and a response file ranks saved candidates locally. Use `--isrc` for a saved ISRC lookup. This mode keeps its original output.

With `--audio youtube-music`, Swoopdl sends the track's ISRC when available, then searches songs and videos as needed. The default query uses all artists and the title in lowercase. A custom `--search-query` skips the ISRC lookup. In custom queries, `{artists}` and `{artist}` both use the first artist. The command returns the selected watch URL without downloading audio. YouTube Music remains the default.

Use `--audio youtube-music,youtube,soundcloud,bandcamp,piped,sliderkz` to try providers in order. Both `music match` and `music download` stop at the first eligible match. If a search fails, the next selected provider gets a chance. The search shares track metadata with the selected services.

YouTube and SoundCloud use the installed yt-dlp for metadata searches. SoundCloud also tries a shorter title query. Bandcamp checks individual track details. Piped searches songs and videos separately and returns YouTube links. If its music video endpoint fails, Piped tries its regular video search. Both video searches return unverified results. Slider.kz depends on the availability of its search service. With `--only-verified-results`, providers without verification metadata may return no matches.

```text
swoopdl-cli music match track.json --audio soundcloud,bandcamp
swoopdl-cli music match track.json --audio piped,youtube --json
```

`--only-verified-results` removes unverified candidates from each search. `--dont-filter-results` selects the first eligible normal result after checking ISRC matches. Otherwise matching uses artist, title, duration, album, explicit status and views. Live search requests missing view counts for close matches. An unavailable count contributes zero. The reference cases come from spotDL 58ced9af. Two intentional normalization differences are `dont-stop` for “Don't Stop” and Hepburn romanization for Japanese text.

## Download catalog tracks

Use `music download` for audio you have permission to download. Install yt-dlp and FFmpeg in Swoopdl. YouTube also needs a supported JavaScript runtime.

```text
swoopdl-cli music download <track-link>
swoopdl-cli music download tracks.spotdl --directory out --threads 2 --bitrate auto --archive done.txt --m3u saved.m3u
swoopdl-cli music download tracks.json --audio youtube-music --only-verified-results --ffmpeg-args "-ar 44100 -ac 2"
```

The default output is a tagged 128k MP3 named `{artists} - {title}.mp3`. The command checks the archive, duplicate paths and existing files before searching. With `--overwrite metadata`, an existing file is retagged locally. With `--overwrite force`, a successful conversion replaces the old file.

Use trusted catalogs. A saved `download_url` takes precedence over matching and can direct yt-dlp to another host. Otherwise the command uses the same search options as live `music match`. Transfer options match `music fetch`. Failed tracks are reported individually. Successful writes enter the playlist and archive in input order. The command exits with an error if any track failed.

For downloads, `--bitrate auto` uses the source audio bitrate or 128k when missing. `--bitrate disable` leaves bitrate selection to the encoder. Both copy matching audio formats unless you supply encoder settings. With `disable`, provider downloads also copy WebM audio into Opus. `--ffmpeg-args` accepts audio settings such as `-ar`, `-ac`, `-b:a`, `-q:a` and filters such as `-af volume=0.8`. Extra inputs, output paths and scripts are rejected.

## Covers, lyrics and tags

Provider downloads use the catalog's saved lyrics and fetch JPEG or PNG covers up to 8 MiB from supported Spotify and YouTube image hosts. Use `--skip-album-art` to omit covers. Use `--cover front.jpg` for one local image. A missing remote cover or lyrics result does not stop conversion.

```text
swoopdl-cli music download tracks.spotdl --lyrics synced genius azlyrics musixmatch --generate-lrc
swoopdl-cli music download tracks.spotdl --force-update-metadata --skip-album-art
swoopdl-cli music fetch track.json --url "https://example.org/recording.wav" --ytm-data
```

Live lyrics searches are opt-in. Providers receive the title and artist. Swoopdl tries the named providers in order. Genius requires your own `GENIUS_ACCESS_TOKEN` or `--genius-access-token`. Prefer the environment variable to keep the token out of shell history. The synced provider uses LRCLIB. `--generate-lrc` writes a sidecar when timed lyrics are available and can query LRCLIB when timing is missing. Existing sidecars are protected against replacement.

`--force-update-metadata` retags an existing output under the default skip policy. Archive filtering still applies. `--ytm-data` prefers the downloaded source's available tag fields. The catalog still determines the output path, and retagging an existing file does not download a new source.

The format comparison uses generated silence, a solid-color cover and a timed test line. Set `SDL_TEST_FFMPEG` to FFmpeg's executable path and run `uv run --no-project --with .tmp/spotdl-ref crates/tools/tests/tag_parity.py` from the repository root.

## Fetch one audio URL

Use `music fetch` with a single catalog track and an explicit HTTP or HTTPS URL you have permission to download. Install yt-dlp and FFmpeg in Swoopdl. For YouTube, install Deno 2.3+ or Node.js 22+.

```text
swoopdl-cli music fetch track.json --url "https://example.org/recording.wav" --directory out --format mp3 --bitrate auto
```

The command stages the source in a temporary directory and removes it after conversion or cancellation. Automatic bitrate uses yt-dlp's audio bitrate when available and falls back to FFprobe. Existing outputs are skipped by default.

Use `--cookie-file` for a Netscape cookie file, `--proxy` for a proxy URL, and `--sponsor-block` to remove marked segments. The cookie file is copied into staging to protect the original. `--yt-dlp-args` accepts quoted network and extractor arguments such as `--yt-dlp-args "--limit-rate 2M --force-ipv4"`. Swoopdl rejects extra inputs, output overrides and execution options. Avoid secrets in command arguments because shell history and process listings can expose them.

## Convert local files

Install or select FFmpeg in Swoopdl. Use files you own or have permission to process. On desktop, choose **Local MP3...** with one track selected and pick its audio file. For multiple tracks, pick a directory containing files named by Spotify track ID, such as `3n3Ppam7vgaVa1iaRUc9Lp.flac`. Then select a destination folder. Existing MP3s are skipped.

```text
swoopdl-cli music convert track.json --source recording.wav --directory out --format flac --cover front.jpg
swoopdl-cli music meta track.json --source recording.mp3 --directory tagged --lyrics lines.lrc --generate-lrc
swoopdl-cli music convert saved.spotdl --source originals --directory out --threads 4 --bitrate 192k --archive done.txt --m3u songs.m3u8
swoopdl-cli music sync saved --previous saved.spotdl --output next.spotdl --source originals --directory out --json
```

`download --source` keeps the existing local `convert` behavior and reads audio from the supplied path. Supported output formats are MP3, FLAC, M4A, Ogg Vorbis, Opus and WAV. `meta` copies the audio stream. Set `--format` for metadata batches and choose a compatible container. All six formats support JPEG or PNG covers. Local cover and lyric files require one track. Use `--lyrics-provider` to extract text from a saved provider page.

Use `--directory` for folders. `--output` is a filename template, defaulting to `{artists} - {title}.{output-ext}`. Other fields include `{artist}`, `{album}`, `{album-artist}`, `{genre}`, `{disc-number}`, `{disc-count}`, `{duration}`, `{year}`, `{original-date}`, `{track-number}`, `{tracks-count}`, `{isrc}`, `{track-id}`, `{publisher}`, `{list-length}`, `{list-position}` and `{list-name}`. Missing fields become empty strings. Use `--restrict` to keep filenames in ASCII.

The default overwrite policy is `skip`. Use `--overwrite force` to replace outputs or `--overwrite metadata` to retag existing outputs without re-encoding. The first track owns a duplicate destination name. Include `{track-id}` to distinguish similar names. A failed conversion leaves the original in place. Successful outputs remain after cancellation. By default, playlists and archives include newly written files only.

### Library updates

`--scan-for-songs` scans the output tree for Spotify URLs in audio tags. Directory links are skipped. `--detect-formats flac,mp3` checks alternate extensions in order. Omit the values to check all supported formats. Under the default skip policy, detected files can enter the playlist and archive. Force and metadata updates target the requested output path. They leave alternate copies intact.

`--create-skip-file` creates an empty marker such as `Song.mp3.skip` after a successful write. `--respect-skip-file` checks that marker before rendering. Use `--max-filename-length 120` to limit each component to 120 UTF-8 bytes including the extension. Bare `--restrict` and `--restrict strict` keep ASCII letters, numbers, dots, underscores and dashes. `--restrict ascii` transliterates names and preserves spaces. `--restrict none` keeps Unicode and the usual path safeguards.

`--playlist-numbering` uses original list position and length, list name, one disc and available playlist owner and artwork. `--playlist-retain-track-cover` applies the same numbering and keeps each track’s artwork.

```text
swoopdl-cli music download tracks.spotdl --directory out --scan-for-songs --detect-formats flac,mp3 --m3u --archive done.txt
swoopdl-cli music convert tracks.spotdl --source originals --directory out --save-file batch.spotdl --print-errors --save-errors failures.txt
swoopdl-cli music meta tagged --redownload --format flac --directory converted
```

Audio jobs accept `--save-file` for the selected catalog after archive filtering. Bare `--m3u` uses the first list name or `playlist.m3u8` in the output folder. `--add-unavailable` includes unavailable tracks in the archive and their planned paths in M3U output when available. This can suppress later retries. `--print-errors` repeats failures on stderr and `--save-errors` writes one line per failure to a new file. Failures still cause a nonzero exit.

`meta --redownload` accepts a catalog, a tagged audio file or a folder of tagged audio. For audio input, Swoopdl reads Spotify track URLs from tags, loads metadata and searches the selected providers. Omit `--redownload` and pass `--source` for local stream copying. A directory with one supported format can supply the format automatically.

### Sync ownership

Sync compares a Spotify source or a local catalog with `--previous`. Without `--directory`, sync only writes a snapshot. With `--directory`, sync downloads tracks missing from the previous snapshot through the same providers as `music download`. Without `--previous`, all selected tracks count as new. Add `--source originals` to import local audio by track ID instead. A failed download or import leaves the previous snapshot intact.

Provider downloads accept `--audio`, `--proxy` and `--cookie-file`. Both modes accept `--format` (default MP3), `--bitrate` (default 128k), `--lyrics` and `--generate-lrc`. Renaming preserves each file’s original extension. By default, existing files stay in place. `--sync-without-deleting` makes this explicit.

```text
swoopdl-cli music sync current.json --previous a.spotdl --directory out --output b.spotdl
swoopdl-cli music sync current.json --source originals --directory out --output first.spotdl --generate-lrc
swoopdl-cli music sync current.json --previous first.spotdl --directory out --output second.spotdl --sync-rename
```

`--sync-rename` updates filenames for changed titles or artists. It uses hard links and requires filesystem support. `--sync-delete` removes audio absent from the new selection. Filtering tracks can therefore cause removals. Add `--sync-remove-lrc` to include owned lyrics in either operation.

Swoopdl records files it created under the app data folder in `music-sync`. Ownership requires a matching snapshot path, snapshot digest, output directory and file digest. Keep the previous snapshot in place. Imported catalogs and earlier snapshots without a receipt grant no authority over existing files. Modified files, links, conflicting targets and paths outside the output folder are refused.

For album folders, use `--output "{artist}/{album}/{title}.{output-ext}"`. Only template separators create folders. Each folder needs a nonempty name. The CLI reports existing files and duplicate paths separately. JSON results include `skip_reason`.

With `--bitrate auto`, matching formats copy the audio stream. For lossy transcoding, Swoopdl reads the first audio stream’s bitrate with FFprobe beside FFmpeg. It falls back to 128k when unavailable. Conversion caps are 320k for MP3 and Vorbis, 510k for Opus and 512k for AAC.

## Offline spotDL comparison

Run `cargo test --offline -p sdl-music --test reference` with dependencies cached. The tests compare scores within `1e-6` and reconstruct the winning YouTube URL from the selected ID and verification flag. To regenerate the data, place spotDL revision `58ced9af` in `.tmp/spotdl-ref` and run the command at the top of `crates/music/tests/reference.py`.

The generator replays spotDL's recorded YouTube Music searches and keeps public fields from the first page. The songs page was empty. Synthetic song results cover multiple artists, equal views and ISRC ties. Both rankers use integer view counts from the fixture, with unavailable counts treated as zero. Live view lookups can change the winner.

The video `Ux1ZvsjNb5M` has emoji around the artist and title. Swoopdl rejects this candidate while spotDL scores it 100. The test checks both outcomes explicitly. The winning URL still matches.

The FFmpeg fixtures record spotDL's arguments with portable paths. Tests compare encoder choices. Swoopdl uses its own progress, metadata and stream-copy options. For example, spotDL copies WebM audio to Opus when no bitrate is specified. Local conversion re-encodes that pair because the extensions differ.

## Remote access

### Desktop

Load a Spotify link, select tracks and use Download to choose an output folder. The format, bitrate, relative filename template and comma-separated provider order apply to Download. Local MP3 keeps its existing conversion defaults. Save selected tracks still exports JSON or M3U8. Folder selection, conversion and export run asynchronously. Hover over a failed row for details.

### Browser and MCP

Pair the browser with Remote Control over HTTPS. The main Add form still exports Spotify metadata as JSON. Open Spotify to search by text or preview a public link. Select a search result or enter a Spotify link, choose audio settings and click Download. Public collections are previews and may omit tracks. A job accepts 1 to 100 visible tracks after explicit filtering.

| Paired POST route | MCP tool | Purpose |
| --- | --- | --- |
| /api/music | spotify_tracks | Public metadata by URL |
| /api/music/search | spotify_search | Guest search by text |
| /api/music/job | spotify_settings | List formats, bitrates and providers |
| /api/music/job | spotify_download | Start a job with url, format, bitrate, providers and optional skip_explicit |
| /api/music/job | spotify_progress | Read state, completed, total, skipped and one-based failed track numbers |
| /api/music/job | spotify_cancel | Stop the active job |

For /api/music/job, send the tool suffix as the JSON operation, for example `{"operation":"progress"}`. MCP defaults to mp3, 128k and youtube-music. MCP jobs require desktop automation to be enabled. Each paired browser has a separate job. Local automation clients share one job. Up to four jobs run concurrently. The desktop keeps the latest status in memory per session and prunes finished sessions at 64 entries. Closing the browser leaves its job running. Reopen the panel to resume polling.

### Comparison with spotDL web

| spotDL setting or feature | Swoopdl behavior |
| --- | --- |
| --host, --port | Remote Control listen address and port, default port 8463 |
| --keep-alive | Existing server connection policy and browser progress polling |
| --allowed-origins | Existing host and same-origin checks, including the browser extension exception |
| --keep-sessions | Pairings persist until revoked. Job state lasts only in memory |
| --web-use-output-dir | Files stay in the desktop download folder. No browser file-serving endpoint |
| --enable-tls, --cert-file, --key-file, --ca-file | Remote Control manages HTTPS. Music requests cannot disable TLS or supply certificates |
| Settings update | Per-job audio choices only. No changes to desktop configuration |

The music CLI does not accept these server flags. Browser and MCP music inputs exclude local files, cookie paths, output paths, custom FFmpeg or yt-dlp arguments and private Spotify account selectors. Public metadata lookup and guest search do not use the desktop Spotify token.
