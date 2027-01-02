//! Local save files and sync snapshots. Imported links are data, never instructions.
use crate::{Result, Song, query, spotify::web};
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs::File, io::BufReader, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Snapshot {
    Sync {
        query: Vec<String>,
        songs: Vec<Song>,
    },
}

pub fn is_catalog(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("spotdl") || e.eq_ignore_ascii_case("json"))
}

pub fn track_id(link: &str) -> Result<&str> {
    let id = link
        .strip_prefix("https://open.spotify.com/track/")
        .unwrap_or_default();
    ensure!(
        id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid Spotify track URL"
    );
    Ok(id)
}

pub fn read(path: &Path) -> Result<Vec<Song>> {
    use std::io::BufRead;
    let file = File::open(path).context("Cannot open Spotify catalog")?;
    ensure!(
        file.metadata()?.is_file(),
        "Expected a regular catalog file"
    );
    let mut reader = BufReader::new(file);
    let snapshot = loop {
        let buf = reader.fill_buf()?;
        ensure!(!buf.is_empty(), "Empty catalog file");
        if let Some(first) = buf.iter().find(|b| !b.is_ascii_whitespace()) {
            break *first == b'{';
        }
        let consumed = buf.len();
        reader.consume(consumed);
    };
    let songs: Vec<Song> = if snapshot {
        let Snapshot::Sync { songs, .. } = serde_json::from_reader(reader)?;
        songs
    } else {
        serde_json::from_reader(reader)?
    };
    for song in &songs {
        track_id(&song.url)?;
    }
    Ok(songs)
}

/// Load local files only for explicitly selected input. Web links always use the API.
pub async fn load(input: &str, skip_explicit: bool) -> Result<Vec<Song>> {
    crate::spotify::Access::default()
        .load(input, skip_explicit)
        .await
}

pub(crate) async fn local(input: &str, skip_explicit: bool) -> Result<Vec<Song>> {
    let path = input.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut tracks = read(Path::new(&path))?;
        tracks.retain(|s| !skip_explicit || !s.explicit);
        Ok(tracks)
    })
    .await?
}

pub(crate) fn from_api(row: &Value) -> std::collections::BTreeMap<String, Value> {
    let album = &row["album"];
    let mut fields = std::collections::BTreeMap::new();
    for (key, value) in [
        ("track_number", &row["track_number"]),
        ("disc_number", &row["disc_number"]),
        ("album_name", &album["name"]),
        ("album_artist", &album["artists"][0]["name"]),
        ("artist_id", &row["artists"][0]["id"]),
        ("album_id", &album["id"]),
        ("tracks_count", &album["total_tracks"]),
        ("album_type", &album["album_type"]),
        ("date", &album["release_date"]),
        ("isrc", &row["external_ids"]["isrc"]),
        ("cover_url", &album["images"][0]["url"]),
        ("popularity", &row["popularity"]),
    ] {
        if !value.is_null() {
            fields.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(ms) = row["duration_ms"].as_u64() {
        fields.insert("duration".into(), json!(ms / 1000));
    }
    if let Some(year) = album["release_date"]
        .as_str()
        .and_then(|s| s.get(..4))
        .and_then(|s| s.parse::<u32>().ok())
    {
        fields.insert("year".into(), json!(year));
    }
    fields
}

/// Supply the required Python Song constructor fields only for interchange files.
pub(crate) fn interchange(song: &Song) -> Result<Value> {
    let id = track_id(&song.url)?;
    let mut value = serde_json::to_value(song)?;
    let fields = value.as_object_mut().context("Invalid track")?;
    let artist = song.artists.first().map(String::as_str).unwrap_or_default();
    fields.insert("song_id".into(), json!(id));
    fields.insert("url".into(), json!(web::track_url(id)));
    for key in ["artist", "album_artist"] {
        fields.entry(key).or_insert_with(|| json!(artist));
    }
    for key in ["album_name", "publisher", "date"] {
        fields.entry(key).or_insert_with(|| json!(""));
    }
    for key in [
        "duration",
        "track_number",
        "tracks_count",
        "disc_number",
        "disc_count",
        "year",
    ] {
        fields.entry(key).or_insert_with(|| json!(0));
    }
    fields.entry("genres").or_insert_with(|| json!([]));
    for key in ["cover_url", "isrc", "copyright_text"] {
        fields.entry(key).or_insert(Value::Null);
    }
    Ok(value)
}

pub fn snapshot(path: &Path, source: &str, tracks: &[Song]) -> Result<()> {
    let clean = if source == "saved"
        || (!source.contains("://") && is_catalog(Path::new(source)) && Path::new(source).is_file())
    {
        source.to_owned()
    } else {
        query::resource(source)?;
        let mut url = url::Url::parse(source.trim())?;
        url.set_query(None);
        url.set_fragment(None);
        url.to_string()
    };
    crate::pipeline::publish(path, |out| {
        write!(
            out,
            "{{\"type\":\"sync\",\"query\":[{}],\"songs\":",
            serde_json::to_string(&clean)?
        )?;
        write_tracks(out, tracks)?;
        out.write_all(b"}")?;
        Ok(())
    })
}

pub(crate) fn write_tracks(out: &mut dyn std::io::Write, tracks: &[Song]) -> Result<()> {
    use serde::Serializer;
    use serde::ser::SerializeSeq;
    let mut serializer = serde_json::Serializer::pretty(out);
    let mut seq = serializer.serialize_seq(Some(tracks.len()))?;
    for track in tracks {
        seq.serialize_element(&interchange(track)?)?;
    }
    seq.end()?;
    Ok(())
}

/// Apply list metadata before expanding filenames and writing tags.
pub fn number_playlist(tracks: &mut [Song], retain_track_cover: bool) {
    for song in tracks {
        let f = &mut song.fields;
        if f.get("list_position").and_then(Value::as_u64).is_none() {
            continue;
        }
        for (src, dst) in [
            ("list_position", "track_number"),
            ("list_length", "tracks_count"),
            ("list_name", "album_name"),
            ("list_author", "album_artist"),
            ("list_cover_url", "cover_url"),
        ] {
            if retain_track_cover && dst == "cover_url" {
                continue;
            }
            if let Some(v) = f.get(src).filter(|v| !v.is_null()).cloned() {
                f.insert(dst.into(), v);
            }
        }
        f.insert("disc_number".into(), json!(1));
        f.insert("disc_count".into(), json!(1));
    }
}
