# Spotify metadata

## Offline catalogs

Drop a local `.spotdl` file on the desktop window and choose **Load tracks**. The CLI accepts local JSON track arrays and `.spotdl` track arrays or sync snapshots. Local files need no Spotify token. The importer reads saved tracks without running embedded queries.

```text
swoopdl-cli music url library.spotdl --json
swoopdl-cli music save library.spotdl --output links.m3u8 --skip-explicit --archive exported.txt
swoopdl-cli music save tracks.json --save-file library.spotdl
```

An archive is a dedicated text file containing one Spotify track URL per line. An export preserves duplicates within a batch. Swoopdl appends unique URLs after the export succeeds. When all tracks already appear in the archive, it creates no output. Keep the archive separate from the catalog and output.

Use a new output name for each export. The desktop save dialog also accepts `.spotdl` and `.m3u` extensions. Catalog files may contain private fields from their source. Review before sharing. Missing numeric fields in Python-compatible exports default to zero. Unknown fields survive import and export but may be rejected by other readers.

## Spotify API and snapshots

```text
swoopdl-cli music sync https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --previous library.spotdl --output current.spotdl
```

Sync compares track URLs and writes a new snapshot containing the current list. It reports the count of new entries and leaves the previous snapshot intact. Omit `--previous` on the first run.

Start Swoopdl with a valid Spotify Web API user access token in the process environment variable `SDL_SPOTIFY_TOKEN`. Use a session scoped to Swoopdl. Child processes can inherit environment variables. Keep the token out of commands, configuration files and screenshots. Restart with a fresh token after it expires.

Paste an open.spotify.com track, album or playlist URL in Add URL, or drop the link on the main window. Choose **Load tracks**, review the selection, then choose **Save selected tracks...**. Skip explicit tracks excludes them from the export. The file extension controls the format.

```text
swoopdl-cli music url https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --json
swoopdl-cli music save https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --output tracks.json --skip-explicit
```

JSON contains the track name, artists, explicit flag and Spotify URL. M3U8 contains Spotify page links, which require Spotify to play. Neither format contains audio. Files must have new names. Cancel during lookup to discard the results. A failed page stops the export. Large lists need memory proportional to the track count.

Access depends on the token and Spotify's playlist permissions. Episodes, unavailable null entries and local files are omitted. This feature does not sign in, refresh tokens, download recordings or synchronize a local library. Respect provider terms and copyright when using music services.

