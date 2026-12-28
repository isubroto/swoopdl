// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted by Swoopdl on 2026-12-28 from upstream 06d7ec44. See docs/upstream-code-reuse.md.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::NamedTempFile;
/// What the joined pieces hold, told from their first bytes: the kind of file a player opens
/// them as while they come (#2541). A stream's own file name (yt-dlp's) may say otherwise: HLS's
/// MPEG-TS pieces are joined into a `.mp4` that yt-dlp remakes once they are all in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// MPEG-TS (HLS's usual pieces).
    Ts,
    /// MP4 (HLS's fMP4 pieces after their init section, DASH's MP4 pieces).
    Mp4,
    /// WebM (DASH's WebM pieces).
    Webm,
    /// AAC in ADTS frames, perhaps after an ID3 tag (HLS's packed audio).
    Aac,
}

impl Container {
    /// Told from the first bytes of the joined pieces; none when they are none of these (or
    /// too few to tell).
    pub fn sniff(b: &[u8]) -> Option<Container> {
        let adts = |b: &[u8]| b.len() >= 2 && b[0] == 0xff && b[1] & 0xf6 == 0xf0;
        if b.len() >= 4 && b[0] == 0x47 && b.get(188).is_none_or(|&s| s == 0x47) {
            return Some(Container::Ts);
        }
        if b.len() >= 8 && matches!(&b[4..8], b"ftyp" | b"styp" | b"moov" | b"moof" | b"sidx") {
            return Some(Container::Mp4);
        }
        if b.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
            return Some(Container::Webm);
        }
        if adts(b) {
            return Some(Container::Aac);
        }
        // An ID3 tag (HLS packed audio's timestamp), its size in four 7-bit bytes, then ADTS.
        if b.len() >= 10 && b.starts_with(b"ID3") {
            let size = b[6..10]
                .iter()
                .fold(0usize, |s, &x| (s << 7) | usize::from(x & 0x7f));
            return b
                .get(10 + size..)
                .filter(|r| adts(r))
                .map(|_| Container::Aac);
        }
        None
    }

    /// The extension a player knows it by.
    pub fn ext(self) -> &'static str {
        match self {
            Container::Ts => "ts",
            Container::Mp4 => "mp4",
            Container::Webm => "webm",
            Container::Aac => "aac",
        }
    }
}

const LIMIT: u64 = 128 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf, u64),
    Pieces { cache: PathBuf, count: usize },
}
fn prefix(mut spans: Vec<(u64, u64)>) -> u64 {
    spans.sort_unstable();
    let mut end = 0;
    for (start, cursor) in spans {
        if start > end {
            break;
        }
        end = end.max(cursor);
    }
    end
}
impl Source {
    pub fn partial(s: &sdl_engine::Snapshot) -> Option<Self> {
        let n = if s.segments.is_empty() {
            s.downloaded
        } else {
            prefix(s.segments.iter().map(|g| (g.start, g.cursor)).collect())
        };
        let path = sdl_engine::naming::part_path(s.file.as_ref()?);
        (n > 0).then_some(Self::File(path, n))
    }
    /// A player never holds the transfer open or sees unwritten ranges.
    pub fn snapshot(&self, stop: &AtomicBool) -> io::Result<NamedTempFile> {
        let count = match self {
            Self::File(..) => 1,
            Self::Pieces { count, .. } => *count,
        };
        let mut output = None;
        let mut remaining = LIMIT;
        let mut buf = vec![0; 65536];
        for i in 0..count {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (path, limit) = match self {
                Self::File(path, n) => (path.clone(), *n),
                Self::Pieces { cache, .. } => (cache.join(format!("0-{i}.media")), u64::MAX),
            };
            if !path.symlink_metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let mut input = File::open(path)?;
            let size = input.metadata()?.len();
            if size == 0 || (limit != u64::MAX && limit > size) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let mut left = remaining.min(limit).min(size);
            while left > 0 {
                if stop.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let n = left.min(buf.len() as u64) as usize;
                input.read_exact(&mut buf[..n])?;
                if output.is_none() {
                    let ext = extension(&buf[..n]).ok_or_else(|| {
                        io::Error::other("Unknown media format or incomplete header")
                    })?;
                    output = Some(
                        tempfile::Builder::new()
                            .prefix("sdl-preview-")
                            .suffix(&format!(".{ext}"))
                            .tempfile()?,
                    );
                }
                output.as_mut().unwrap().write_all(&buf[..n])?;
                left -= n as u64;
                remaining -= n as u64;
            }
            if remaining == 0 {
                break;
            }
        }
        output.ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}
fn extension(b: &[u8]) -> Option<&'static str> {
    if let Some(c) = Container::sniff(b) {
        return Some(c.ext());
    }
    if b.starts_with(b"ID3") || (b.len() >= 2 && b[0] == 255 && b[1] & 0xfe == 0xfa) {
        return Some("mp3");
    }
    if b.starts_with(b"fLaC") {
        return Some("flac");
    }
    if b.starts_with(b"OggS") {
        return Some("ogg");
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE") {
        return Some("wav");
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn preview_gap_retry_and_interruption() {
        assert_eq!(prefix(vec![(10, 22), (0, 4), (4, 8)]), 8);
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("0-0.media");
        let s = Source::Pieces {
            cache: d.path().into(),
            count: 2,
        };
        let stop = AtomicBool::new(false);
        fs::write(&path, b"not media").unwrap();
        assert_eq!(s.snapshot(&stop).unwrap_err().kind(), io::ErrorKind::Other);
        fs::write(&path, b"OggSabc").unwrap();
        assert_eq!(
            s.snapshot(&stop).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(d.path().join("0-1.media"), b"def").unwrap();
        let copy = s.snapshot(&stop).unwrap();
        assert_eq!(fs::read(copy.path()).unwrap(), b"OggSabcdef");
        assert_eq!(
            s.snapshot(&AtomicBool::new(true)).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(fs::read(&path).unwrap(), b"OggSabc");
        let file = Source::File(path.clone(), 4);
        assert_eq!(
            fs::read(file.snapshot(&stop).unwrap().path()).unwrap(),
            b"OggS"
        );
        fs::write(path, b"").unwrap();
        assert!(file.snapshot(&stop).is_err());
    }
}
