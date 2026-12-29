//! Stored-entry packaging adapted from MDM f8f341e partpack.rs, GPL-3.0-or-later.
//! Modified 2026-12-18 for Swoopdl. Never extract names supplied by an archive.
use super::*;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const MDM: &str = "mdm-unfinished.json";
const PROTECTED: &str = "sdl-protected-v1.json";
const DATA: &str = "data.bin";

#[derive(Serialize, Deserialize)]
struct Mdm {
    mdm_unfinished: u64,
    file_name: String,
    referer: Option<Url>,
    #[serde(default)]
    description: String,
    resume: serde_json::Value,
}

fn encode(m: &Manifest) -> io::Result<Vec<u8>> {
    let mut resume = serde_json::to_value(&m.resume)?;
    if let Some(flag) = resume.as_object_mut().unwrap().remove("asked_as_sdl") {
        resume["asked_as_mdm"] = flag;
    }
    Ok(serde_json::to_vec(&Mdm {
        mdm_unfinished: 1,
        file_name: plain_name(&m.resume.dest)?.into(),
        referer: m.referer.clone(),
        description: m.description.clone(),
        resume,
    })?)
}

fn decode(bytes: &[u8]) -> io::Result<Manifest> {
    let mut src: Mdm = serde_json::from_slice(bytes)?;
    let state = src
        .resume
        .as_object_mut()
        .ok_or_else(|| invalid("Missing MDM state"))?;
    if src.mdm_unfinished != 1
        || state
            .get("content_encoding")
            .is_some_and(|v| !v.is_null() && v != "identity")
    {
        return Err(invalid("Unsupported MDM version or encoded content"));
    }
    if let Some(flag) = state.remove("asked_as_mdm") {
        state.insert("asked_as_sdl".into(), flag);
    }
    let mut resume: ResumeState = serde_json::from_value(src.resume)?;
    resume.dest = src.file_name.into();
    // MDM can include plaintext logins, headers and cookies. Ignore them all.
    scrub(&mut resume.url);
    scrub(&mut resume.final_url);
    if let Some(url) = &mut src.referer {
        scrub(url)
    }
    Ok(Manifest {
        resume,
        referer: src.referer,
        description: src.description,
        session: None,
    })
}

pub(super) fn write(
    out: &mut File,
    m: &Manifest,
    part: &mut File,
    copy: &Copying,
    password: &str,
) -> io::Result<()> {
    let mut zip = ZipWriter::new(out);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let (name, bytes, options, hash) = if password.is_empty() {
        (MDM, encode(m)?, stored, None)
    } else {
        let bytes = serde_json::to_vec(m)?;
        let hash = Sha256::new_with_prefix(&bytes);
        (
            PROTECTED,
            bytes,
            stored.with_aes_encryption(AesMode::Aes256, password),
            Some(hash),
        )
    };
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid("Package metadata too large"));
    }
    zip.start_file(name, options)?;
    zip.write_all(&bytes)?;
    let large = m.resume.downloaded() + 64 >= u32::MAX as u64;
    zip.start_file(DATA, options.large_file(large))?;
    write_ranges(copy, &m.resume, part, &mut zip, hash)?;
    zip.finish()?;
    Ok(())
}

pub(super) struct Package {
    zip: ZipArchive<File>,
    password: String,
    hash: Option<Sha256>,
}

impl Package {
    pub(super) fn unpack(
        &mut self,
        copy: &Copying,
        state: &ResumeState,
        part: &mut File,
    ) -> io::Result<()> {
        let mut data = if self.password.is_empty() {
            self.zip.by_name(DATA)?
        } else {
            self.zip.by_name_decrypt(DATA, self.password.as_bytes())?
        };
        read_ranges(copy, state, part, &mut data, self.hash.take())
    }
}

// MDM and Swoopdl use two entries, no archive comment, and a small central
// directory, including when ZIP64 is needed for payload offsets or lengths.
fn preflight(file: &mut File) -> io::Result<()> {
    file.seek(SeekFrom::End(-22))?;
    let mut end = [0; 22];
    file.read_exact(&mut end)?;
    if !end.starts_with(b"PK\x05\x06") || end[20..] != [0, 0] {
        return Err(invalid("Truncated package"));
    }
    let count = u16::from_le_bytes([end[10], end[11]]);
    let size = u32::from_le_bytes(end[12..16].try_into().unwrap());
    if !matches!(count, 2 | u16::MAX) || (size > 65536 && size != u32::MAX) {
        return Err(invalid("Invalid package directory"));
    }
    if count == u16::MAX || size == u32::MAX || end[16..20] == [255; 4] {
        file.seek(SeekFrom::End(-98))?;
        let mut record = [0; 76];
        file.read_exact(&mut record)?;
        if !record.starts_with(b"PK\x06\x06")
            || !record[56..].starts_with(b"PK\x06\x07")
            || u64::from_le_bytes(record[32..40].try_into().unwrap()) != 2
            || u64::from_le_bytes(record[40..48].try_into().unwrap()) > 65536
        {
            return Err(invalid("Invalid ZIP64 package directory"));
        }
    }
    file.rewind()
}

pub(super) fn read(mut file: File, password: &str, allow_session: bool) -> io::Result<Incoming> {
    preflight(&mut file)?;
    let mut zip = ZipArchive::new(file)?;
    if zip.len() != 2 {
        return Err(invalid("Expected two package entries"));
    }
    let protected = zip.index_for_name(PROTECTED).is_some();
    let name = if protected { PROTECTED } else { MDM };
    if protected && password.is_empty() {
        return Err(invalid("Enter the package passphrase and retry"));
    }
    for entry in [name, DATA] {
        let index = zip
            .index_for_name(entry)
            .ok_or_else(|| invalid("Missing package entry"))?;
        if protected
            && !zip
                .get_aes_verification_key_and_salt(index)?
                .is_some_and(|a| a.aes_mode == AesMode::Aes256)
        {
            return Err(invalid("Expected AES-256 package"));
        }
        let f = zip.by_index_raw(index)?;
        if f.encrypted() != protected
            || f.compression() != CompressionMethod::Stored
            || f.size() > MAX_SIZE + 32
            || f.compressed_size() != f.size() + if protected { 28 } else { 0 }
            || (entry == name && f.size() > MAX_MANIFEST)
        {
            return Err(invalid("Unsupported package entry or size"));
        }
    }
    let mut bytes = Vec::new();
    {
        let f = if protected {
            zip.by_name_decrypt(name, password.as_bytes())
                .map_err(|_| invalid("Wrong passphrase or damaged package"))?
        } else {
            zip.by_name(name)?
        };
        let size = f.size();
        f.take(MAX_MANIFEST + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(invalid("Incomplete package description"));
        }
    }
    let mut manifest: Manifest = if protected {
        serde_json::from_slice(&bytes)?
    } else {
        decode(&bytes)?
    };
    if !allow_session && let Some(session) = &mut manifest.session {
        session.cookies = None;
        session.headers.clear();
    }
    let held = manifest.validate()?;
    if zip.by_name_raw(DATA.as_bytes())?.size() != held + if protected { 32 } else { 0 } {
        return Err(invalid("Package length mismatch"));
    }
    let hash = protected.then(|| Sha256::new_with_prefix(bytes));
    let password = if protected {
        password.into()
    } else {
        String::new()
    };
    Ok(Incoming {
        manifest,
        payload: Payload::Archive(Box::new(Package {
            zip,
            password,
            hash,
        })),
    })
}
