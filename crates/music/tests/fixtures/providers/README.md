# Provider search fixtures

These files contain selected public metadata fields. They contain no audio, streaming credentials or cookies.

- YouTube and SoundCloud came from yt-dlp flat searches for `NASA space sounds`.
- Bandcamp combines a `field recording` autocomplete result with its track details.
- Piped came from a `NASA` search with the `music_songs` filter.
- Slider.kz is synthetic. Its search service refused the connection during recording. The fixture exercises relative links and rejection of off-site links.

The live metadata check uses the installed helper and contacts the first four services.

```text
cargo test -p sdl-tools --lib live_provider_metadata -- --ignored --nocapture
```
