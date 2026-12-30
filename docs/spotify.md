# Spotify metadata

Start Swoopdl with a valid Spotify Web API user access token in the process environment variable `SDL_SPOTIFY_TOKEN`. Use a session scoped to Swoopdl. Child processes can inherit environment variables. Keep the token out of commands, configuration files and screenshots. Restart with a fresh token after it expires.

Paste an open.spotify.com track, album or playlist URL in Add URL, or drop the link on the main window. Choose **Load tracks**, review the selection, then choose **Save selected tracks...**. Skip explicit tracks excludes them from the export. The file extension controls the format.

```text
swoopdl-cli music url https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --json
swoopdl-cli music save https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp --output tracks.json --skip-explicit
```

JSON contains the track name, artists, explicit flag and Spotify URL. M3U8 contains Spotify page links, which require Spotify to play. Neither format contains audio. Files must have new names. Cancel during lookup to discard the results. A failed page stops the export. Large lists need memory proportional to the track count.

Access depends on the token and Spotify's playlist permissions. Episodes, unavailable null entries and local files are omitted. This feature does not sign in, refresh tokens, download recordings or synchronize a local library. Respect provider terms and copyright when using music services.

