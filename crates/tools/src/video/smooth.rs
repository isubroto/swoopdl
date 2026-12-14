//! Initialization for the single-track ISO BMFF fragments in Smooth Streaming.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

pub(super) struct Track {
    timescale: u32,
    duration: u64,
    language: u16,
    width: u16,
    height: u16,
    video: bool,
    sample_entry: Vec<u8>,
}

impl Track {
    pub(super) fn parse(format: &Value) -> Option<Self> {
        let params = &format["_download_params"];
        let duration = params["duration"].as_u64().filter(|&n| n > 0)?;
        let timescale = u32::try_from(params["timescale"].as_u64()?).ok()?;
        if timescale == 0 {
            return None;
        }
        let private = params["codec_private_data"].as_str().unwrap_or_default();
        if private.len() > 16 * 1024 {
            return None;
        }
        let private = hex::decode(private).ok()?;
        let fourcc = params["fourcc"].as_str()?;
        let (video, width, height, sample_entry) = match params["stream_type"].as_str()? {
            "video"
                if matches!(fourcc, "H264" | "AVC1")
                    && format["vcodec"].as_str() == Some(fourcc)
                    && format["acodec"].as_str() == Some("none") =>
            {
                let width = u16::try_from(params["width"].as_u64()?).ok()?;
                let height = u16::try_from(params["height"].as_u64()?).ok()?;
                let nal_length = params["nal_unit_length_field"].as_u64().unwrap_or(4);
                (
                    true,
                    width,
                    height,
                    avc(width, height, nal_length, &private)?,
                )
            }
            "audio"
                if fourcc == "AACL"
                    && format["acodec"].as_str() == Some(fourcc)
                    && format["vcodec"].as_str() == Some("none") =>
            {
                (false, 0, 0, aac(params, private)?)
            }
            _ => return None,
        };
        let language = params["language"]
            .as_str()
            .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_lowercase()))
            .unwrap_or("und")
            .bytes()
            .fold(0_u16, |code, b| (code << 5) | u16::from(b - b'`'));
        Some(Self {
            timescale,
            duration,
            language,
            width,
            height,
            video,
            sample_entry,
        })
    }

    pub(super) fn initialization(&self, fragment: &Path) -> io::Result<Vec<u8>> {
        let mut file = File::open(fragment)?;
        let length = file.metadata()?.len();
        let moof = find_box(&mut file, length, b"moof")?;
        let traf = find_box(&mut file, moof, b"traf")?;
        let tfhd = find_box(&mut file, traf, b"tfhd")?;
        if tfhd - file.stream_position()? < 8 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let id = u32::from_be_bytes(header[4..].try_into().unwrap());
        if id == 0 || id == u32::MAX {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(self.header(id))
    }

    pub(super) fn header(&self, id: u32) -> Vec<u8> {
        const MATRIX: [u8; 36] = [
            0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 64, 0, 0, 0,
        ];
        let mut movie = [0; 108]; // mvhd, version 1
        movie[16..20].copy_from_slice(&self.timescale.to_be_bytes());
        movie[20..28].copy_from_slice(&self.duration.to_be_bytes());
        movie[29] = 1; // rate (16.16)
        movie[32] = 1; // volume (8.8)
        movie[44..80].copy_from_slice(&MATRIX);
        movie[104..108].copy_from_slice(&(id + 1).to_be_bytes());

        let mut track = [0; 92]; // tkhd, version 1
        track[16..20].copy_from_slice(&id.to_be_bytes());
        track[24..32].copy_from_slice(&self.duration.to_be_bytes());
        track[44] = u8::from(!self.video);
        track[48..84].copy_from_slice(&MATRIX);
        track[84..86].copy_from_slice(&self.width.to_be_bytes());
        track[88..90].copy_from_slice(&self.height.to_be_bytes());

        let mut media = [0; 32]; // mdhd, version 1
        media[16..20].copy_from_slice(&self.timescale.to_be_bytes());
        media[20..28].copy_from_slice(&self.duration.to_be_bytes());
        media[28..30].copy_from_slice(&self.language.to_be_bytes());
        let mut handler = [0; 21];
        handler[4..8].copy_from_slice(if self.video { b"vide" } else { b"soun" });
        let media_header = if self.video {
            full_box(b"vmhd", 0, 1, &[0; 8])
        } else {
            full_box(b"smhd", 0, 0, &[0; 4])
        };
        let data_url = full_box(b"url ", 0, 1, &[]);
        let references = full_box(
            b"dref",
            0,
            0,
            &[&1_u32.to_be_bytes()[..], &data_url].concat(),
        );
        let descriptions = [&1_u32.to_be_bytes()[..], &self.sample_entry].concat();
        let table = atom(
            b"stbl",
            &[
                &full_box(b"stsd", 0, 0, &descriptions),
                &full_box(b"stts", 0, 0, &[0; 4]),
                &full_box(b"stsc", 0, 0, &[0; 4]),
                &full_box(b"stsz", 0, 0, &[0; 8]),
                &full_box(b"stco", 0, 0, &[0; 4]),
            ],
        );
        let media_info = atom(
            b"minf",
            &[&media_header, &atom(b"dinf", &[&references]), &table],
        );
        let media = atom(
            b"mdia",
            &[
                &full_box(b"mdhd", 1, 0, &media),
                &full_box(b"hdlr", 0, 0, &handler),
                &media_info,
            ],
        );
        let track = atom(b"trak", &[&full_box(b"tkhd", 1, 7, &track), &media]);
        let mut defaults = [0; 20]; // trex
        defaults[..4].copy_from_slice(&id.to_be_bytes());
        defaults[7] = 1; // sample description index
        let extends = atom(b"mvex", &[&full_box(b"trex", 0, 0, &defaults)]);
        [
            atom(b"ftyp", &[b"isml\0\0\0\x01piffiso2"]),
            atom(
                b"moov",
                &[&full_box(b"mvhd", 1, 0, &movie), &track, &extends],
            ),
        ]
        .concat()
    }
}

fn avc(width: u16, height: u16, nal_length: u64, private: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || !matches!(nal_length, 1 | 2 | 4) {
        return None;
    }
    // CodecPrivateData carries Annex B SPS and PPS. avcC stores lengths instead of start codes.
    let mut sps = Vec::new();
    let mut pps = Vec::new();
    let mut start = 0;
    for (index, bytes) in private.windows(3).enumerate() {
        if bytes != [0, 0, 1] {
            continue;
        }
        let end = if index > 0 && private[index - 1] == 0 {
            index - 1
        } else {
            index
        };
        if let Some(nal) = private.get(start..end) {
            parameter_set(nal, &mut sps, &mut pps);
        }
        start = index + 3;
    }
    parameter_set(private.get(start..)?, &mut sps, &mut pps);
    if start == 0 || sps.is_empty() || sps.len() > 31 || pps.is_empty() || pps.len() > 255 {
        return None;
    }
    let mut config = vec![1];
    config.extend_from_slice(sps[0].get(1..4)?);
    config.extend_from_slice(&[0xfc | (nal_length as u8 - 1), 0xe0 | sps.len() as u8]);
    for set in sps {
        config.extend_from_slice(&u16::try_from(set.len()).ok()?.to_be_bytes());
        config.extend_from_slice(set);
    }
    config.push(pps.len() as u8);
    for set in pps {
        config.extend_from_slice(&u16::try_from(set.len()).ok()?.to_be_bytes());
        config.extend_from_slice(set);
    }
    let mut sample = [0; 78]; // VisualSampleEntry after its box header
    sample[7] = 1;
    sample[24..26].copy_from_slice(&width.to_be_bytes());
    sample[26..28].copy_from_slice(&height.to_be_bytes());
    sample[29] = 72;
    sample[33] = 72;
    sample[41] = 1;
    sample[75..78].copy_from_slice(&[24, 255, 255]);
    Some(atom(b"avc1", &[&sample, &atom(b"avcC", &[&config])]))
}

fn parameter_set<'a>(nal: &'a [u8], sps: &mut Vec<&'a [u8]>, pps: &mut Vec<&'a [u8]>) {
    match nal.first().map(|byte| byte & 31) {
        Some(7) => sps.push(nal),
        Some(8) => pps.push(nal),
        _ => {}
    }
}

fn aac(params: &Value, mut private: Vec<u8>) -> Option<Vec<u8>> {
    let rate = u32::try_from(params["sampling_rate"].as_u64()?).ok()?;
    let channels = u16::try_from(params["channels"].as_u64().unwrap_or(2)).ok()?;
    let bits = u16::try_from(params["bits_per_sample"].as_u64().unwrap_or(16)).ok()?;
    if rate == 0 || channels == 0 {
        return None;
    }
    if private.is_empty() {
        let frequencies = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let frequency = frequencies.iter().position(|&n| n == rate)? as u16;
        let channel_config = match channels {
            1..=6 => channels,
            8 => 7,
            _ => return None,
        };
        // AAC-LC AudioSpecificConfig.
        private.extend_from_slice(
            &((2 << 11) | (frequency << 7) | (channel_config << 3)).to_be_bytes(),
        );
    }
    if private.len() < 2 {
        return None;
    }
    let mut decoder = vec![0x40, 0x15]; // MPEG-4 audio, audio stream
    decoder.extend_from_slice(&[0; 11]); // buffer size and bit rates
    decoder.extend(descriptor(5, &private));
    let mut es = vec![0, 1, 0]; // ES ID and flags
    es.extend(descriptor(4, &decoder));
    es.extend(descriptor(6, &[2])); // predefined MP4 SL configuration

    let mut sample = [0; 28]; // AudioSampleEntry after its box header
    sample[7] = 1;
    sample[16..18].copy_from_slice(&channels.to_be_bytes());
    sample[18..20].copy_from_slice(&bits.to_be_bytes());
    // High sample rates are represented in AudioSpecificConfig.
    sample[24..26].copy_from_slice(&u16::try_from(rate).unwrap_or(0).to_be_bytes());
    Some(atom(
        b"mp4a",
        &[&sample, &full_box(b"esds", 0, 0, &descriptor(3, &es))],
    ))
}

fn descriptor(tag: u8, payload: &[u8]) -> Vec<u8> {
    let length = payload.len();
    let mut bytes = vec![tag];
    if length >= 128 {
        bytes.push(0x80 | (length >> 7) as u8);
    }
    bytes.push((length & 127) as u8);
    bytes.extend_from_slice(payload);
    bytes
}

fn atom(kind: &[u8; 4], payload: &[&[u8]]) -> Vec<u8> {
    let length = 8 + payload.iter().map(|part| part.len()).sum::<usize>();
    let mut bytes = Vec::with_capacity(length);
    bytes.extend_from_slice(&(length as u32).to_be_bytes());
    bytes.extend_from_slice(kind);
    for part in payload {
        bytes.extend_from_slice(part);
    }
    bytes
}

fn full_box(kind: &[u8; 4], version: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    atom(kind, &[&[version, 0, 0, flags], payload])
}

/// Skip payloads by seeking, so even large first fragments need only a few header reads.
fn find_box(file: &mut File, limit: u64, kind: &[u8; 4]) -> io::Result<u64> {
    let mut start = file.stream_position()?;
    while limit - start >= 8 {
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let size = match u32::from_be_bytes(header[..4].try_into().unwrap()) {
            0 => limit - start,
            1 if limit - start >= 16 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                u64::from_be_bytes(extended)
            }
            size => u64::from(size),
        };
        if size < file.stream_position()? - start || size > limit - start {
            break;
        }
        let end = start + size;
        if &header[4..] == kind {
            return Ok(end);
        }
        start = end;
        file.seek(SeekFrom::Start(start))?;
    }
    Err(io::ErrorKind::InvalidData.into())
}
