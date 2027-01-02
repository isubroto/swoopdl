use anyhow::{Result, ensure};
use lofty::{
    TextEncoding,
    config::WriteOptions,
    id3::v2::{
        BinaryFrame, CommentFrame, Frame, FrameId, Id3v2Tag, SyncTextContentType,
        SynchronizedTextFrame, TimestampFormat, UnsynchronizedTextFrame,
    },
    mp4::{Atom, AtomData, AtomIdent, Ilst},
    ogg::tag::VorbisComments,
    picture::{MimeType, Picture, PictureType},
    prelude::*,
    tag::{Tag, TagType},
};
use sdl_music::{Song, lyrics};
use std::path::Path;

#[derive(Default)]
pub struct Metadata {
    pub skip_album_art: bool,
    pub providers: Vec<String>,
    pub genius_token: Option<String>,
    pub generate_lrc: bool,
    pub force_update: bool,
    pub ytm_data: bool,
}

pub(super) struct Extras {
    pub picture: Option<Picture>,
    pub lyrics: Option<String>,
    pub lrc: Option<String>,
}

fn picture(data: &[u8]) -> Result<Picture> {
    let mut pic = Picture::from_reader(&mut &data[..])?;
    ensure!(
        matches!(pic.mime_type(), Some(MimeType::Jpeg | MimeType::Png)),
        "Expected JPEG or PNG"
    );
    pic.set_pic_type(PictureType::CoverFront);
    pic.set_description(Some("Cover".into()));
    Ok(pic)
}

impl Metadata {
    pub(super) async fn load(&self, song: &Song, job: &super::Job) -> Result<Extras> {
        let remote = matches!(job.source, super::Source::Provider(_));
        let client = lyrics::live::client()?;
        let picture = if self.skip_album_art {
            None
        } else if let Some(path) = &job.cover {
            ensure!(path.is_file(), "Cover must be a local JPEG or PNG");
            Some(picture(&std::fs::read(path)?)?)
        } else if remote {
            lyrics::live::cover(&client, song)
                .await
                .and_then(|data| picture(&data).ok())
        } else {
            None
        };
        let saved = song
            .fields
            .get("lyrics")
            .and_then(|v| v.as_str())
            .filter(|s| (remote || self.generate_lrc) && !s.trim().is_empty());
        let mut text = job.lyrics.clone();
        if text.is_none() && !self.force_update {
            text = saved.map(str::to_owned);
        }
        if text.is_none() {
            for name in &self.providers {
                text =
                    lyrics::live::search(&client, song, name, self.genius_token.as_deref()).await;
                if text.is_some() {
                    break;
                }
            }
        }
        let text = text.or_else(|| saved.map(str::to_owned));
        let mut lrc = text.as_deref().and_then(lyrics::synced::extract);
        if self.generate_lrc
            && lrc.is_none()
            && (text.is_some() || !self.providers.iter().any(|p| p == "synced"))
        {
            lrc = lyrics::live::search(&client, song, "synced", None).await;
        }
        Ok(Extras {
            picture,
            lyrics: if text
                .as_deref()
                .is_some_and(|t| t.trim_start().starts_with('{'))
                && lrc.is_some()
            {
                lrc.clone()
            } else {
                text.or_else(|| lrc.clone())
            },
            lrc,
        })
    }
}

fn timed(text: &str) -> Vec<(u32, String)> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        let mut times = Vec::new();
        while let Some((time, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            let Some((min, sec)) = time.split_once(':') else {
                break;
            };
            let (Ok(m), Ok(s)) = (min.parse::<u32>(), sec.parse::<f64>()) else {
                break;
            };
            if !(0.0..60.0).contains(&s) {
                break;
            }
            if let Some(ms) = m
                .checked_mul(60000)
                .and_then(|t| t.checked_add((s * 1000.).round() as u32))
            {
                times.push(ms);
            }
            rest = tail;
        }
        rows.extend(times.into_iter().map(|ms| (ms, rest.to_owned())));
    }
    rows
}

pub(super) fn write(
    path: &Path,
    song: &Song,
    opts: &sdl_music::Options,
    extra: Extras,
    skip_art: bool,
) -> Result<()> {
    let fmt = opts.format.as_str();
    let kind = match fmt {
        "wav" | "mp3" => TagType::Id3v2,
        "m4a" => TagType::Mp4Ilst,
        _ => TagType::VorbisComments,
    };
    let mut file = lofty::read_from_path(path)?;
    let mut tag = file.remove(kind).unwrap_or_else(|| Tag::new(kind));
    let field = |k: &str| {
        song.fields
            .get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    };
    tag.set_title(song.name.clone());
    tag.set_artist(song.artists.join(&opts.id3_separator));
    for (key, name) in [
        (ItemKey::AlbumTitle, "album_name"),
        (ItemKey::RecordingDate, "date"),
        (ItemKey::CopyrightMessage, "copyright_text"),
        (ItemKey::Isrc, "isrc"),
        (
            match fmt {
                "wav" => ItemKey::Composer,
                "m4a" => ItemKey::EncoderSoftware,
                _ => ItemKey::EncodedBy,
            },
            "publisher",
        ),
    ] {
        if let Some(value) = field(name) {
            tag.insert_text(key, value.to_owned());
        }
    }
    if fmt != "wav"
        && let Some(artist) =
            field("album_artist").or_else(|| song.artists.first().map(String::as_str))
    {
        tag.insert_text(ItemKey::AlbumArtist, artist.to_owned());
    }
    for (key, name) in [
        (ItemKey::TrackNumber, "track_number"),
        (ItemKey::TrackTotal, "tracks_count"),
        (ItemKey::DiscNumber, "disc_number"),
        (ItemKey::DiscTotal, "disc_count"),
    ] {
        if fmt == "wav" && matches!(key, ItemKey::DiscNumber | ItemKey::DiscTotal) {
            continue;
        }
        if let Some(value) = song
            .fields
            .get(name)
            .and_then(|v| v.as_u64())
            .filter(|n| *n > 0)
        {
            tag.insert_text(key, value.to_string());
        }
    }
    if let Some(genre) = song.fields.get("genres").and_then(|v| v[0].as_str()) {
        tag.set_genre(if fmt == "wav" {
            genre.to_owned()
        } else {
            genre
                .split_whitespace()
                .map(|word| {
                    let mut chars = word.chars();
                    chars.next().unwrap().to_uppercase().to_string()
                        + &chars.as_str().to_lowercase()
                })
                .collect::<Vec<_>>()
                .join(" ")
        });
    }
    if let Some(url) = field("download_url").and_then(|s| url::Url::parse(s).ok())
        && matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none()
    {
        let mut clean = url.clone();
        clean.set_query(None);
        clean.set_fragment(None);
        if matches!(
            url.domain(),
            Some("music.youtube.com" | "www.youtube.com" | "youtube.com")
        ) && let Some((_, id)) = url.query_pairs().find(|(key, _)| key == "v")
        {
            clean.query_pairs_mut().append_pair("v", &id);
        }
        tag.set_comment(clean.into());
    }
    if skip_art || extra.picture.is_some() {
        tag.remove_picture_type(PictureType::CoverFront);
    }
    if let Some(pic) = extra.picture {
        tag.push_picture(pic);
    }
    if let Some(text) = &extra.lyrics
        && kind != TagType::Id3v2
    {
        tag.insert_text(ItemKey::Lyrics, text.clone());
    }
    let write = WriteOptions::default().use_id3v23(fmt == "mp3");
    match kind {
        TagType::Id3v2 => {
            if fmt != "wav" {
                tag.insert_text(ItemKey::AudioSourceUrl, song.url.clone());
            }
            let mut id3 = Id3v2Tag::from(tag);
            if fmt == "wav" {
                // spotDL's WAVE writer emits a single NUL in its WOAS frame.
                id3.insert(Frame::Binary(BinaryFrame::new(
                    FrameId::new("WOAS")?,
                    vec![0],
                )));
            }
            if let Some(value) = song
                .fields
                .get("popularity")
                .and_then(|v| v.as_u64())
                .filter(|n| *n > 0)
            {
                if fmt == "wav" {
                    id3.insert(Frame::Comment(CommentFrame::new(
                        TextEncoding::UTF8,
                        *b"eng",
                        "",
                        format!("Spotify Popularity: {value}"),
                    )));
                } else {
                    // Empty owner, rating, no optional play counter (spotDL POPM).
                    id3.insert(Frame::Binary(BinaryFrame::new(
                        FrameId::new("POPM")?,
                        vec![0, (value.min(100) * 255 / 100) as u8],
                    )));
                }
            }
            if let Some(text) = extra.lyrics {
                let rows = timed(&text);
                let plain = if rows.is_empty() {
                    text
                } else {
                    let plain = rows
                        .iter()
                        .map(|(_, s)| s.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let sync = SynchronizedTextFrame::new(
                        if fmt == "mp3" {
                            TextEncoding::UTF16
                        } else {
                            TextEncoding::UTF8
                        },
                        *b"XXX",
                        TimestampFormat::MS,
                        SyncTextContentType::Lyrics,
                        None,
                        rows,
                    );
                    id3.insert(Frame::Binary(BinaryFrame::new(
                        FrameId::new("SYLT")?,
                        sync.as_bytes(write)?,
                    )));
                    plain
                };
                id3.insert(Frame::UnsynchronizedText(UnsynchronizedTextFrame::new(
                    TextEncoding::UTF8,
                    *b"XXX",
                    "",
                    plain,
                )));
            }
            id3.save_to_path(path, write)?;
        }
        TagType::Mp4Ilst => {
            tag.remove_key(ItemKey::Isrc);
            let mut ilst = Ilst::from(tag);
            ilst.insert(Atom::new(
                AtomIdent::Freeform {
                    mean: "spotdl".into(),
                    name: "WOAS".into(),
                },
                AtomData::UTF8(song.url.clone()),
            ));
            ilst.insert(Atom::new(
                AtomIdent::Fourcc(*b"rtng"),
                AtomData::SignedInteger(if song.explicit { 4 } else { 2 }),
            ));
            ilst.save_to_path(path, write)?;
        }
        _ => {
            let mut comments = VorbisComments::from(tag);
            comments.insert("WOAS".into(), song.url.clone());
            comments.save_to_path(path, write)?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn multiple_lrc_times_and_fractional_seconds() {
        assert_eq!(
            super::timed("[ar:Example]\n[00:01.5][01:02.034]Line\n[00:60.0]Invalid"),
            [(1500, "Line".into()), (62034, "Line".into())]
        );
    }
}
