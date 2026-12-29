//! Portable unfinished downloads. Adapted 2026-12-18 from MDM f8f341e
//! crates/app/src/partpack.rs (GPL-3.0-or-later). Swoopdl has its own wire format.
//! Plain direct transfers use magic/version, little-endian JSON length, manifest, each [start, cursor),
//! then SHA-256 over everything preceding it. Protected and MDM files use archive.rs.
//! Verified torrent pieces use torrent.rs. No full-size intermediate archive.
use crate::{
    listbackup::{has_files, is_link, path_key},
    model::{Category, Item, Status},
};
use sdl_engine::{
    naming::{self, part_path},
    planner::Planner,
    state::{ResumeState, state_path},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use tempfile::NamedTempFile;
use url::Url;

mod archive;
mod torrent;
pub(crate) use torrent::verify_share_files;

const MAGIC: &[u8; 8] = b"SDLPART\x01";
const MAX_MANIFEST: u64 = 1 << 20;
const MAX_SIZE: u64 = 1 << 44;
const MAX_SEGMENTS: usize = 4096;
const CHUNK: usize = 1 << 20;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn address_ok(url: &Url) -> bool {
    url.has_host() && url.scheme() != "ed2k" && sdl_engine::supported(url)
}

/// Whether the default, unencrypted export is allowed.
fn exportable(i: &Item) -> bool {
    eligible(i) && !i.context.private
}

pub fn eligible(i: &Item) -> bool {
    i.live.is_none()
        && !i.archive_busy
        && !i.archive_damaged
        && !i.backup_history_only
        && i.video.is_none()
        && i.gallery.is_none()
        && i.zip_pick.is_none()
        && i.torrent_check.is_none()
        && i.remote.is_none()
        && i.site.is_none()
        && i.huggingface.is_none()
        && i.context.post.is_none()
        && matches!(i.status, Status::Stopped | Status::Error | Status::Queued)
        && i.downloaded > 0
        && if i.torrent.is_some() {
            !i.context.private && i.size.is_some_and(|size| i.downloaded < size)
        } else {
            i.resumable != Some(false) && address_ok(&i.url)
        }
}

#[derive(Clone)]
pub struct Source {
    dest: PathBuf,
    url: Url,
    referer: Option<String>,
    description: String,
    session: Session,
    torrent: Option<crate::torrents::TorrentSpec>,
}

impl Source {
    pub fn of(i: &Item) -> Self {
        Self {
            dest: i.dest.clone(),
            torrent: i.torrent.clone(),
            url: i.url.clone(),
            referer: i.context.referer.clone(),
            description: i.description.clone(),
            session: Session {
                private: !exportable(i),
                cookies: i.context.cookies.clone(),
                headers: i.context.curl_headers.clone().unwrap_or_default(),
            },
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Session {
    private: bool,
    cookies: Option<String>,
    headers: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    resume: ResumeState,
    referer: Option<Url>,
    description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<Session>,
}

fn plain_name(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|name| {
            !name.is_empty()
                && naming::sanitize(name) == *name
                && name
                    .split('.')
                    .next()
                    .is_some_and(|stem| stem.trim_end() == stem)
        })
        .ok_or_else(|| invalid("Unsafe file name"))
}

fn scrub(url: &mut Url) {
    let _ = url.set_password(None);
    let _ = url.set_username("");
    url.set_fragment(None);
}

impl Manifest {
    fn validate(&self) -> io::Result<u64> {
        let s = &self.resume;
        plain_name(&s.dest)?;
        if !s.portable() || s.size == 0 || s.size > MAX_SIZE || s.segments.len() > MAX_SEGMENTS {
            return Err(invalid("Unsupported resume state or size"));
        }
        for url in [&s.url, &s.final_url]
            .into_iter()
            .chain(self.referer.as_ref())
        {
            if !address_ok(url) || !url.username().is_empty() || url.password().is_some() {
                return Err(invalid("Invalid address or embedded login"));
            }
        }
        if self
            .referer
            .as_ref()
            .is_some_and(|u| !matches!(u.scheme(), "http" | "https"))
            || s.checksum
                .as_ref()
                .is_some_and(|h| sdl_engine::verify::Hash::parse(&h.display()).as_ref() != Some(h))
        {
            return Err(invalid("Invalid referrer or checksum"));
        }
        if let Some(session) = &self.session {
            if session.headers.len() > 128 {
                return Err(invalid("Too many request headers"));
            }
            let mut checked = Vec::new();
            for (name, value) in &session.headers {
                crate::curl::add_header(&mut checked, name, value).map_err(invalid)?;
            }
            if checked != session.headers
                || session
                    .cookies
                    .as_ref()
                    .is_some_and(|v| reqwest::header::HeaderValue::from_str(v).is_err())
            {
                return Err(invalid("Invalid request data"));
            }
        }
        let planner =
            Planner::resume(s.size, 1, &s.segments).map_err(|_| invalid("Invalid segment map"))?;
        let held = planner.downloaded();
        if held == 0 || held == s.size {
            return Err(invalid("Expected a partial download"));
        }
        Ok(held)
    }

    fn item(&self, id: u64, dest: PathBuf) -> Item {
        let mut i = Item::new(
            id,
            self.resume.url.clone(),
            dest.clone(),
            Category::of(&dest.file_name().unwrap_or_default().to_string_lossy()),
        );
        i.size = Some(self.resume.size);
        i.downloaded = self.resume.downloaded();
        i.status = Status::Stopped;
        i.resumable = Some(true);
        // A different installation may have a debrid account configured for this host.
        i.direct = true;
        i.checksum.clone_from(&self.resume.checksum);
        i.description.clone_from(&self.description);
        if let Some(session) = &self.session {
            i.context.private = session.private;
            i.context.cookies.clone_from(&session.cookies);
            if !session.headers.is_empty() {
                i.context.curl_headers = Some(session.headers.clone());
            }
        }
        i.context.referer = self.referer.as_ref().map(ToString::to_string);
        i
    }
}

#[derive(Default)]
struct Copying {
    stop: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
}

impl Copying {
    fn check(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Transfer cancelled",
            ));
        }
        Ok(())
    }

    fn ranges(
        &self,
        s: &ResumeState,
        part: &mut File,
        mut transfer: impl FnMut(&mut File, &mut [u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.total.store(s.downloaded(), Ordering::Relaxed);
        let mut buf = vec![0; CHUNK];
        for segment in &s.segments {
            part.seek(SeekFrom::Start(segment.start))?;
            let mut left = segment.cursor - segment.start;
            while left > 0 {
                self.check()?;
                let n = left.min(CHUNK as u64) as usize;
                let bytes = &mut buf[..n];
                transfer(part, bytes)?;
                left -= n as u64;
                self.done.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
        self.check()
    }
}

fn regular(path: &Path) -> io::Result<File> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || is_link(&meta) {
        return Err(invalid("Expected a regular file"));
    }
    File::open(path)
}

fn folder(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| invalid("Choose an existing folder"))
}

fn write_ranges(
    copy: &Copying,
    state: &ResumeState,
    part: &mut File,
    out: &mut impl Write,
    mut hash: Option<Sha256>,
) -> io::Result<()> {
    copy.ranges(state, part, |input, bytes| {
        input.read_exact(bytes)?;
        if let Some(h) = &mut hash {
            h.update(&*bytes);
        }
        out.write_all(bytes)
    })?;
    if let Some(h) = hash {
        out.write_all(&h.finalize())?;
    }
    Ok(())
}

fn read_ranges(
    copy: &Copying,
    state: &ResumeState,
    part: &mut File,
    input: &mut impl Read,
    mut hash: Option<Sha256>,
) -> io::Result<()> {
    copy.ranges(state, part, |output, bytes| {
        input.read_exact(bytes)?;
        if let Some(h) = &mut hash {
            h.update(&*bytes);
        }
        output.write_all(bytes)
    })?;
    if let Some(h) = hash {
        let mut digest = [0; 32];
        input.read_exact(&mut digest)?;
        if h.finalize()[..] != digest {
            return Err(invalid("Damaged package (SHA-256 mismatch)"));
        }
    }
    // The final read also checks ZIP CRC or AES authentication.
    if input.read(&mut [0])? != 0 {
        return Err(invalid("Unexpected data after package"));
    }
    Ok(())
}

#[derive(Default, Clone)]
struct Settings {
    include: bool,
    mdm: bool,
    credentials: bool,
    password: String,
}

#[cfg(test)]
fn export(src: &Source, include: bool, to: &Path, copy: &Copying) -> io::Result<()> {
    save_package(
        src,
        &Settings {
            include,
            ..Default::default()
        },
        to,
        copy,
    )
}
fn save_package(src: &Source, settings: &Settings, to: &Path, copy: &Copying) -> io::Result<()> {
    let include = settings.include;
    let protected = !settings.password.is_empty();
    if settings.mdm && (protected || settings.credentials || src.session.private) {
        return Err(invalid(
            "MDM packages cannot carry private sessions or passwords",
        ));
    }
    if (settings.credentials || src.session.private || protected)
        && settings.password.trim().chars().count() < 16
    {
        return Err(invalid(
            "Use a unique package passphrase of at least 16 characters",
        ));
    }
    if path_key(to) == path_key(&src.dest) || has_files(to) {
        return Err(invalid("Choose an unused package name"));
    }
    let _lock =
        naming::reserve(&src.dest).ok_or_else(|| invalid("Stop the download before exporting"))?;
    let path = state_path(&src.dest);
    let mut bytes = Vec::new();
    regular(&path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid("Resume state too large"));
    }
    let mut resume = ResumeState::decode(&bytes).map_err(io::Error::other)?;
    let expected_url = if sdl_engine::ftp::is_ftp(&src.url) {
        sdl_engine::ftp::without_password(&src.url)
    } else {
        src.url.clone()
    };
    if resume.dest != src.dest || resume.url != expected_url {
        return Err(invalid("Resume state belongs to another download"));
    }
    resume.dest = PathBuf::from(
        src.dest
            .file_name()
            .ok_or_else(|| invalid("Missing file name"))?,
    );
    scrub(&mut resume.url);
    scrub(&mut resume.final_url);
    let mut referer = None;
    if include && let Some(text) = &src.referer {
        let mut url = Url::parse(text).map_err(|_| invalid("Invalid referrer"))?;
        scrub(&mut url);
        referer = Some(url);
    }
    let manifest = Manifest {
        session: protected.then(|| {
            if settings.credentials {
                src.session.clone()
            } else {
                Session {
                    private: src.session.private,
                    ..Default::default()
                }
            }
        }),
        resume,
        referer,
        description: if include {
            src.description.clone()
        } else {
            String::new()
        },
    };
    manifest.validate()?;
    let json = serde_json::to_vec(&manifest)?;
    if json.len() as u64 > MAX_MANIFEST {
        return Err(invalid("Package metadata too large"));
    }
    let mut part = regular(&part_path(&src.dest))?;
    if part.metadata()?.len() != manifest.resume.size {
        return Err(invalid("Partial file size changed"));
    }
    let mut package = NamedTempFile::new_in(folder(to)?)?;
    if settings.mdm || protected {
        archive::write(
            package.as_file_mut(),
            &manifest,
            &mut part,
            copy,
            &settings.password,
        )?;
    } else {
        let mut hash = Sha256::new();
        for field in [MAGIC.as_slice(), &(json.len() as u32).to_le_bytes(), &json] {
            package.write_all(field)?;
            hash.update(field);
        }
        write_ranges(copy, &manifest.resume, &mut part, &mut package, Some(hash))?;
    }
    package.as_file().sync_all()?;
    copy.check()?;
    package.persist_noclobber(to).map_err(|e| e.error)?;
    Ok(())
}

struct Incoming {
    payload: Payload,
    manifest: Manifest,
}

enum Payload {
    Raw(File, Sha256),
    Archive(Box<archive::Package>),
}
#[cfg(test)]
fn read(path: &Path) -> io::Result<Incoming> {
    open_package(path, "", false)
}

fn open_package(path: &Path, password: &str, allow_session: bool) -> io::Result<Incoming> {
    let mut file = regular(path)?;
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    if header.starts_with(b"PK\x03\x04") {
        return archive::read(file, password, allow_session);
    }
    if &header[..8] != MAGIC {
        return Err(invalid("Unsupported Swoopdl package or version"));
    }
    let len = u32::from_le_bytes(header[8..].try_into().unwrap()) as u64;
    if len > MAX_MANIFEST {
        return Err(invalid("Package metadata too large"));
    }
    let mut json = vec![0; len as usize];
    file.read_exact(&mut json)?;
    let manifest: Manifest = serde_json::from_slice(&json)?;
    if manifest.session.is_some() {
        return Err(invalid("Unprotected session data"));
    }
    if file.metadata()?.len() != 12 + len + manifest.validate()? + 32 {
        return Err(invalid("Package length mismatch"));
    }
    let mut hash = Sha256::new();
    hash.update(header);
    hash.update(json);
    Ok(Incoming {
        payload: Payload::Raw(file, hash),
        manifest,
    })
}

pub enum Staged {
    File(Box<StagedFile>),
    Torrent(Box<torrent::Imported>),
}
pub struct StagedFile {
    part: NamedTempFile,
    state: NamedTempFile,
    manifest: Manifest,
    _lock: naming::Reservation,
}

fn stage(mut inc: Incoming, dest: PathBuf, copy: &Copying) -> io::Result<Staged> {
    copy.check()?;
    let dir = folder(&dest)?;
    plain_name(Path::new(
        dest.file_name()
            .ok_or_else(|| invalid("Missing file name"))?,
    ))?;
    let lock = naming::reserve(&dest).ok_or_else(|| invalid("File in use"))?;
    if !naming::path_fits(&dest) || has_files(&dest) {
        return Err(invalid("Choose a new, shorter or unused file name"));
    }
    let mut part = NamedTempFile::new_in(dir)?;
    let mut state = NamedTempFile::new_in(dir)?;
    let s = &mut inc.manifest.resume;
    s.prepare_part(part.as_file())?;
    match inc.payload {
        Payload::Raw(mut input, hash) => {
            read_ranges(copy, s, part.as_file_mut(), &mut input, Some(hash))?
        }
        Payload::Archive(mut archive) => archive.unpack(copy, s, part.as_file_mut())?,
    }
    (crate::app::mark_hook(&s.url, inc.manifest.referer.as_ref().map(Url::as_str)).0)(part.path());
    part.as_file().sync_all()?;
    s.dest = dest;
    serde_json::to_writer(&mut state, s)?;
    state.as_file().sync_all()?;
    copy.check()?;
    Ok(Staged::File(Box::new(StagedFile {
        part,
        state,
        manifest: inc.manifest,
        _lock: lock,
    })))
}

impl Staged {
    /// Publish only after verification. Roll back our own files if saving the list fails.
    pub fn commit(
        self,
        id: u64,
        items: &mut Vec<Item>,
        save: impl FnOnce(&[Item]) -> io::Result<()>,
    ) -> io::Result<()> {
        match self {
            Self::File(data) => data.commit(id, items, save),
            Self::Torrent(data) => data.commit(id, items, save),
        }
    }
}

impl StagedFile {
    fn commit(
        self,
        id: u64,
        items: &mut Vec<Item>,
        save: impl FnOnce(&[Item]) -> io::Result<()>,
    ) -> io::Result<()> {
        let dest = &self.manifest.resume.dest;
        let key = path_key(dest);
        if has_files(dest) || items.iter().any(|i| path_key(&i.dest) == key) {
            return Err(invalid("Destination taken. Retry with another name."));
        }
        let part = part_path(dest);
        let state = state_path(dest);
        self.part.persist_noclobber(&part).map_err(|e| e.error)?;
        if let Err(e) = self.state.persist_noclobber(&state) {
            let _ = std::fs::remove_file(part);
            return Err(e.error);
        }
        items.push(self.manifest.item(id, dest.clone()));
        if let Err(e) = save(items) {
            items.pop();
            let _ = std::fs::remove_file(state);
            let _ = std::fs::remove_file(part);
            return Err(e);
        }
        Ok(())
    }
}

pub enum Event {
    Saved(PathBuf),
    Ready(Box<Staged>),
    Cancelled,
}

fn choose_export(dialog: rfd::FileDialog, src: &Source, mdm: bool) -> Option<PathBuf> {
    use crate::i18n::t;
    let ext = if mdm { "mdmpart" } else { "sdlpart" };
    let name = src.dest.file_name()?.to_string_lossy();
    let mut path = dialog
        .add_filter(t("Unfinished download"), &[ext])
        .set_title(t("Export unfinished download"))
        .set_file_name(format!("{name}.{ext}"))
        .save_file()?;
    if !path
        .extension()
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(ext))
    {
        path.as_mut_os_string().push(format!(".{ext}"));
    }
    Some(path)
}

fn choose_import(dialog: rfd::FileDialog) -> Option<PathBuf> {
    use crate::i18n::t;
    dialog
        .add_filter(t("Unfinished download"), &["sdlpart", "mdmpart"])
        .set_title(t("Import unfinished download"))
        .pick_file()
}

fn choose_destination(dialog: rfd::FileDialog, inc: &Incoming) -> io::Result<Option<PathBuf>> {
    let s = &inc.manifest.resume;
    let title = format!(
        "{} — {} / {} — {}",
        crate::i18n::t("Choose an unused download name"),
        sdl_engine::disk::human(s.downloaded()),
        sdl_engine::disk::human(s.size),
        s.url.host_str().unwrap_or_default()
    );
    Ok(dialog
        .set_title(title)
        .set_file_name(plain_name(&s.dest)?)
        .save_file())
}

fn run(source: Option<Source>, settings: Settings, copy: &Copying) -> io::Result<Event> {
    use crate::i18n::t;
    if let Some(src) = source {
        let Some(path) = choose_export(rfd::FileDialog::new(), &src, settings.mdm) else {
            return Ok(Event::Cancelled);
        };
        copy.check()?;
        if let Some(spec) = &src.torrent {
            torrent::export(spec, &path, copy)?;
        } else {
            save_package(&src, &settings, &path, copy)?;
        }
        Ok(Event::Saved(path))
    } else {
        let Some(path) = choose_import(rfd::FileDialog::new()) else {
            return Ok(Event::Cancelled);
        };
        copy.check()?;
        let mut input = regular(&path)?;
        let mut magic = [0; 8];
        input.read_exact(&mut magic)?;
        if &magic == torrent::MAGIC {
            let Some(parent) = rfd::FileDialog::new()
                .set_title(t("Choose where to create a new torrent folder"))
                .pick_folder()
            else {
                return Ok(Event::Cancelled);
            };
            let restored = torrent::unpack(input, &parent, copy)?;
            return Ok(Event::Ready(Box::new(Staged::Torrent(Box::new(restored)))));
        }
        drop(input);
        let inc = open_package(&path, &settings.password, settings.credentials)?;
        let Some(dest) = choose_destination(rfd::FileDialog::new(), &inc)? else {
            return Ok(Event::Cancelled);
        };
        Ok(Event::Ready(Box::new(stage(inc, dest, copy)?)))
    }
}

pub struct Dialog {
    source: Option<Source>,
    settings: Settings,
    copy: Arc<Copying>,
    rx: Option<mpsc::Receiver<io::Result<Event>>>,
    error: Option<String>,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        self.copy.stop.store(true, Ordering::Relaxed);
    }
}

impl Dialog {
    pub fn new(source: Option<Source>) -> Self {
        Self {
            source,
            settings: Settings::default(),
            copy: Default::default(),
            rx: None,
            error: None,
        }
    }

    fn start(&mut self, ctx: &egui::Context) -> io::Result<()> {
        self.copy = Default::default();
        self.error = None;
        let (tx, rx) = mpsc::channel();
        let copy = self.copy.clone();
        let source = self.source.clone();
        let settings = self.settings.clone();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("unfinished-download".into())
            .spawn(move || {
                let _ = tx.send(run(source, settings, &copy));
                wake.request_repaint();
            })?;
        self.rx = Some(rx);
        Ok(())
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Event> {
        use crate::{
            dialogs::{self, Outcome},
            i18n::t,
            winui::{self, ButtonKind, r},
        };
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(Event::Ready(_))) if self.copy.stop.load(Ordering::Relaxed) => {
                    return Some(Event::Cancelled);
                }
                Ok(Ok(event)) => return Some(event),
                Ok(Err(_)) if self.copy.stop.load(Ordering::Relaxed) => {
                    return Some(Event::Cancelled);
                }
                Ok(Err(e)) => {
                    self.error = Some(e.to_string());
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some(t("Transfer worker stopped").into());
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150))
                }
            }
        }
        let running = self.rx.is_some();
        let exporting = self.source.is_some();
        let is_torrent = self.source.as_ref().is_some_and(|s| s.torrent.is_some());
        let title = if exporting {
            "Export unfinished download"
        } else {
            "Import unfinished download"
        };
        let text = if let Some(error) = &self.error {
            error.clone()
        } else if is_torrent {
            t("Only verified pieces and torrent metadata are exported. Tracker links can contain private tokens. Keep this unencrypted package private.").into()
        } else if let Some(src) = &self.source {
            format!(
                "{}\n{}",
                src.dest.file_name().unwrap_or_default().to_string_lossy(),
                t(
                    "Signed links may grant access. Use a unique passphrase of 16+ characters for private downloads or sign-in data. Site passwords stay here."
                )
            )
        } else {
            t("Choose a trusted .sdlpart or .mdmpart and an unused destination. Review the stopped download before resuming. MDM sign-in data is ignored.").into()
        };
        let key = "unfinished-transfer";
        let extra = dialogs::grow_extra(ctx, key);
        let action = dialogs::question(
            ctx,
            key,
            title,
            [460., if is_torrent { 154. } else { 250. } + extra],
            false,
            winui::BG(),
            |ui, o| {
                let p = ui.painter().clone();
                let lines = winui::paragraph(
                    &p,
                    o.x + 12.,
                    o.y + 22.,
                    &text,
                    winui::TEXT(),
                    o.x + 448.,
                    13.,
                );
                dialogs::grow_to(ui.ctx(), key, lines, 4);
                let o = o + egui::vec2(0., extra);
                if !is_torrent {
                    if exporting {
                        winui::checkbox(
                            ui,
                            o + egui::vec2(12., 78.),
                            &mut self.settings.include,
                            "Include referrer and description (may contain private data)",
                            !running,
                        );
                    }
                    let private = self.source.as_ref().is_some_and(|s| s.session.private);
                    if exporting && !private {
                        winui::checkbox(
                            ui,
                            o + egui::vec2(12., 103.),
                            &mut self.settings.mdm,
                            "Export for MDM (.mdmpart, unencrypted)",
                            !running
                                && self.settings.password.is_empty()
                                && !self.settings.credentials,
                        );
                    }
                    if private {
                        winui::text(
                            &p,
                            o.x + 12.,
                            o.y + 116.,
                            t("Private download — passphrase required"),
                            winui::TEXT(),
                        );
                    }
                    let mutable = !running && !self.settings.mdm;
                    let has_auth = self.source.as_ref().is_none_or(|s| {
                        s.session.cookies.is_some() || !s.session.headers.is_empty()
                    });
                    winui::checkbox(
                        ui,
                        o + egui::vec2(12., 130.),
                        &mut self.settings.credentials,
                        if exporting {
                            "Include cookies and request headers (requires encryption)"
                        } else {
                            "Use encrypted cookies and request headers for this session"
                        },
                        mutable && has_auth,
                    );
                    winui::text(
                        &p,
                        o.x + 12.,
                        o.y + 167.,
                        t("Package passphrase (leave blank for an unencrypted file)"),
                        winui::TEXT(),
                    );
                    winui::edit(
                        ui,
                        r(o, 12., 176., 436., 23.),
                        &mut self.settings.password,
                        mutable,
                        true,
                    );
                }
                let o = o + egui::vec2(0., if is_torrent { 0. } else { 96. });
                if running {
                    let total = self.copy.total.load(Ordering::Relaxed);
                    let done = self.copy.done.load(Ordering::Relaxed);
                    winui::progress_bar(
                        &p,
                        r(o, 12., 119., 230., 16.),
                        (total > 0).then(|| done as f32 / total as f32),
                        ui.input(|i| i.time),
                    );
                }
                let label = if self.error.is_some() {
                    "Retry"
                } else if exporting {
                    "Export..."
                } else {
                    "Import..."
                };
                if winui::button(
                    ui,
                    r(o, 260., 115., 90., 24.),
                    label,
                    if running {
                        ButtonKind::Disabled
                    } else {
                        ButtonKind::Default
                    },
                    false,
                    None,
                )
                .clicked()
                    && !running
                {
                    return Outcome::Done(());
                }
                if winui::button(
                    ui,
                    r(o, 358., 115., 90., 24.),
                    "Cancel",
                    ButtonKind::Normal,
                    false,
                    None,
                )
                .clicked()
                    || winui::escape_pressed(ui)
                {
                    return Outcome::Closed;
                }
                Outcome::Open
            },
        );
        match action {
            Outcome::Closed if running => self.copy.stop.store(true, Ordering::Relaxed),
            Outcome::Closed => return Some(Event::Cancelled),
            Outcome::Done(()) => {
                if let Err(e) = self.start(ctx) {
                    self.error = Some(e.to_string())
                }
            }
            Outcome::Open => {}
        }
        None
    }
}

#[cfg(test)]
mod tests;
