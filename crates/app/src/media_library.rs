use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Context, TextureHandle, Ui, vec2};
use sdl_tools::Installed;
use sdl_tools::local_media::{self, Profile};
use tokio::runtime::Handle;

use crate::dialogs::{self, Outcome};
use crate::i18n::t;
use crate::model::{Item, Status};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Video,
    Audio,
}

fn kind(path: &Path) -> Option<Kind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => Some(Kind::Image),
        "mp4" | "mkv" | "webm" | "mov" | "m4v" | "avi" | "flv" | "mpg" | "mpeg" | "wmv" | "ts" => {
            Some(Kind::Video)
        }
        "mp3" | "m4a" | "aac" | "wav" | "flac" | "opus" | "ogg" | "oga" | "wma" | "aif"
        | "aiff" => Some(Kind::Audio),
        _ => None,
    }
}

enum Source {
    File(PathBuf),
    Gallery(PathBuf),
    Torrent {
        folder: PathBuf,
        metadata: PathBuf,
        selected: Option<Vec<usize>>,
        destination: PathBuf,
    },
}

impl Source {
    fn from_item(item: &Item) -> Option<Self> {
        if item.status != Status::Complete {
            return None;
        }
        if item.gallery.is_some() {
            return Some(Self::Gallery(item.dest.clone()));
        }
        if let Some(spec) = &item.torrent {
            if let Some(metadata) = crate::torrents::torrent_file(&spec.hash) {
                return Some(Self::Torrent {
                    folder: spec.folder.clone(),
                    metadata,
                    selected: spec.files.clone(),
                    destination: item.dest.clone(),
                });
            }
        }
        kind(&item.dest).map(|_| Self::File(item.dest.clone()))
    }
}

struct Entry {
    name: String,
    search: String,
    path: PathBuf,
}

type Thumbnail = (PathBuf, Option<egui::ColorImage>);

struct Job {
    result: Receiver<std::io::Result<PathBuf>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn scan(sources: Vec<Source>) -> Vec<Entry> {
    let mut paths = BTreeSet::new();
    for source in sources {
        match source {
            Source::File(path) => {
                paths.insert(path);
            }
            Source::Gallery(path) => {
                let mut dirs = vec![path];
                while let Some(dir) = dirs.pop() {
                    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                        continue;
                    }
                    if let Ok(entries) = dir.read_dir() {
                        for entry in entries.flatten() {
                            if let Ok(ty) = entry.file_type() {
                                if ty.is_dir() {
                                    dirs.push(entry.path());
                                } else if ty.is_file() && kind(&entry.path()).is_some() {
                                    paths.insert(entry.path());
                                }
                            }
                        }
                    }
                }
            }
            Source::Torrent {
                folder,
                metadata,
                selected,
                destination,
            } => {
                if let Ok(bytes) = sdl_torrent::read_file(&metadata)
                    && let Ok(files) = sdl_torrent::files_from_bytes(&bytes)
                {
                    paths.extend(files.into_iter().enumerate().filter_map(|(index, file)| {
                        if file.padding
                            || selected.as_ref().is_some_and(|ids| !ids.contains(&index))
                        {
                            return None;
                        }
                        let path = folder.join(file.path);
                        (kind(&path).is_some()
                            && path
                                .metadata()
                                .is_ok_and(|m| m.is_file() && m.len() == file.size))
                        .then_some(path)
                    }));
                } else if kind(&destination).is_some() {
                    paths.insert(destination);
                }
            }
        }
    }
    let mut entries: Vec<_> = paths
        .into_iter()
        .filter(|path| path.is_file())
        .map(|path| {
            let name = file_name(&path);
            let search = name.to_lowercase();
            Entry { name, search, path }
        })
        .collect();
    entries.sort_by(|a, b| a.search.cmp(&b.search));
    entries
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn worker<T: Send + 'static>(
    rt: &Handle,
    ctx: &Context,
    task: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (send, recv) = mpsc::channel();
    let ctx = ctx.clone();
    rt.spawn_blocking(move || {
        let _ = send.send(task());
        ctx.request_repaint();
    });
    recv
}

fn take<T>(job: &mut Option<Receiver<T>>) -> Option<Result<T, TryRecvError>> {
    let result = job.as_ref()?.try_recv();
    if matches!(result, Err(TryRecvError::Empty)) {
        return None;
    }
    *job = None;
    Some(result)
}

#[derive(Default)]
pub struct Dialog {
    visible: bool,
    tools: bool,
    entries: Vec<Entry>,
    filtered: Vec<usize>,
    query: String,
    selected: Option<usize>,
    scan: Option<Receiver<Vec<Entry>>>,
    thumb: Option<Receiver<Thumbnail>>,
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    thumb_order: VecDeque<PathBuf>,
    ffmpeg: Option<Installed>,
    helpers: Option<crate::helpers::Programs>,
    inputs: Vec<PathBuf>,
    operation: Option<Profile>,
    job: Option<Job>,
    result: Option<Result<PathBuf, String>>,
}

impl Dialog {
    pub fn open(&mut self, tools: bool, items: &[Item], rt: &Handle, ctx: &Context) {
        let was_visible = self.visible;
        self.visible = true;
        self.tools = tools;
        if !was_visible {
            self.find_ffmpeg();
        }
        if !tools && (!was_visible || self.entries.is_empty()) {
            self.refresh(items, rt, ctx);
        }
        dialogs::raise(ctx, egui::ViewportId::from_hash_of("media-library"));
    }

    fn find_ffmpeg(&mut self) {
        let ffmpeg = sdl_tools::tools_dir()
            .as_deref()
            .and_then(sdl_tools::ffmpeg::installed);
        if ffmpeg != self.ffmpeg {
            self.clear_thumbnails();
        }
        self.ffmpeg = ffmpeg;
    }

    fn clear_thumbnails(&mut self) {
        self.thumb = None;
        self.thumbs.clear();
        self.thumb_order.clear();
    }

    fn refresh(&mut self, items: &[Item], rt: &Handle, ctx: &Context) {
        if self.scan.is_none() {
            let sources = items.iter().filter_map(Source::from_item).collect();
            self.scan = Some(worker(rt, ctx, move || scan(sources)));
        }
    }

    fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.filtered = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.search.contains(&query).then_some(index))
            .collect();
    }

    pub fn show(&mut self, ctx: &Context, rt: &Handle, items: &[Item]) {
        if !self.visible {
            return;
        }
        if let Some(result) = take(&mut self.scan) {
            self.entries = result.unwrap_or_default();
            self.selected = None;
            self.clear_thumbnails();
            self.filter();
        }
        if let Some(Ok((path, pixels))) = take(&mut self.thumb) {
            if self.thumb_order.len() >= 128
                && let Some(old) = self.thumb_order.pop_front()
            {
                self.thumbs.remove(&old);
            }
            let texture = pixels.map(|pixels| {
                ctx.load_texture("media thumbnail", pixels, egui::TextureOptions::LINEAR)
            });
            self.thumb_order.push_back(path.clone());
            self.thumbs.insert(path, texture);
        }
        if let Some(result) = self.job.as_ref().map(|job| job.result.try_recv())
            && !matches!(result, Err(TryRecvError::Empty))
        {
            self.job = None;
            self.result = Some(match result {
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::Interrupted => {
                    Err(t("Local job cancelled.").to_owned())
                }
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err(t("The local job stopped unexpectedly.").to_owned()),
            });
        }
        let outcome = dialogs::window(
            ctx,
            "media-library",
            "Media library and local tools",
            [680.0, 478.0],
            false,
            crate::winui::BG(),
            |ui, origin| {
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        origin + vec2(12.0, 12.0),
                        vec2(656.0, 454.0),
                    )),
                    |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_value(&mut self.tools, false, t("Media library"))
                                .changed()
                                && !self.tools
                            {
                                self.refresh(items, rt, ctx);
                            }
                            ui.selectable_value(&mut self.tools, true, t("Local tools"));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button(t("Close")).clicked() {
                                        self.visible = false;
                                    }
                                },
                            );
                        });
                        ui.separator();
                        if self.tools {
                            self.local_tools(ui, rt);
                        } else {
                            self.library(ui, rt, items);
                        }
                    },
                );
                if self.visible {
                    Outcome::<()>::Open
                } else {
                    Outcome::Closed
                }
            },
        );
        if !matches!(outcome, Outcome::Open) {
            self.visible = false;
            self.helpers = None;
            return;
        }
        if let Some(helpers) = &mut self.helpers
            && !matches!(helpers.show(ctx, rt), Outcome::Open)
        {
            self.helpers = None;
            self.find_ffmpeg();
        }
    }

    fn library(&mut self, ui: &mut Ui, rt: &Handle, items: &[Item]) {
        ui.horizontal(|ui| {
            if ui
                .add(egui::TextEdit::singleline(&mut self.query).hint_text(t("Search media")))
                .changed()
            {
                self.filter();
                self.selected = None;
            }
            if ui
                .add_enabled(self.scan.is_none(), egui::Button::new(t("Refresh")))
                .clicked()
            {
                self.refresh(items, rt, ui.ctx());
            }
            if self.scan.is_some() {
                ui.spinner();
            }
            if self.ffmpeg.is_none()
                && ui
                    .button(t("Helpers..."))
                    .on_hover_text(t("FFmpeg is required for video thumbnails."))
                    .clicked()
            {
                self.helpers
                    .get_or_insert_with(crate::helpers::Programs::new);
            }
        });
        ui.horizontal(|ui| {
            let entry = self.selected.and_then(|index| self.entries.get(index));
            if ui
                .add_enabled(entry.is_some(), egui::Button::new(t("Open")))
                .clicked()
                && let Some(entry) = entry
            {
                dialogs::open_file(&entry.path);
            }
            if ui
                .add_enabled(entry.is_some(), egui::Button::new(t("Open folder")))
                .clicked()
                && let Some(entry) = entry
            {
                dialogs::show_in_folder(&entry.path);
            }
            if ui
                .add_enabled(
                    entry.is_some() && self.job.is_none(),
                    egui::Button::new(t("Use in local tools")),
                )
                .clicked()
                && let Some(entry) = entry
            {
                self.set_inputs(vec![entry.path.clone()]);
                self.tools = true;
            }
        });
        if self.filtered.is_empty() {
            ui.label(if self.scan.is_some() {
                t("Reading completed downloads...")
            } else {
                t("No matching completed media.")
            });
            return;
        }
        egui::ScrollArea::vertical()
            .max_height(365.0)
            .auto_shrink([false, true])
            .show_rows(ui, 54.0, self.filtered.len(), |ui, rows| {
                for row in rows {
                    let index = self.filtered[row];
                    let entry = &self.entries[index];
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(80.0, 54.0), egui::Sense::hover());
                        if let Some(Some(texture)) = self.thumbs.get(&entry.path) {
                            let size = texture.size_vec2();
                            let fit = (rect.width() / size.x).min(rect.height() / size.y);
                            let image = egui::Rect::from_center_size(rect.center(), size * fit);
                            ui.painter().image(
                                texture.id(),
                                image,
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                egui::Color32::WHITE,
                            );
                        } else {
                            crate::fileicons::paint(
                                ui,
                                ui.painter(),
                                crate::fileicons::Kind::File(&entry.name),
                                egui::Rect::from_center_size(rect.center(), vec2(28.0, 28.0)),
                            );
                            if self.thumb.is_none() && !self.thumbs.contains_key(&entry.path) {
                                let path = entry.path.clone();
                                let ffmpeg = self.ffmpeg.clone();
                                self.thumb = Some(worker(rt, ui.ctx(), move || {
                                    let pixels = thumbnail(&path, ffmpeg.as_ref());
                                    (path, pixels)
                                }));
                            }
                        }
                        let response = ui
                            .add_sized(
                                [ui.available_width(), 48.0],
                                egui::Button::selectable(self.selected == Some(index), &entry.name)
                                    .truncate(),
                            )
                            .on_hover_text(entry.path.display().to_string());
                        if response.clicked() {
                            self.selected = Some(index);
                        }
                        if response.double_clicked() {
                            dialogs::open_file(&entry.path);
                        }
                    });
                }
            });
    }

    fn set_inputs(&mut self, inputs: Vec<PathBuf>) {
        self.operation = available_profiles(&inputs).first().copied();
        self.inputs = inputs;
        self.result = None;
    }

    fn local_tools(&mut self, ui: &mut Ui, rt: &Handle) {
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            if ui.button(t("Choose files...")).clicked()
                && let Some(files) = rfd::FileDialog::new().pick_files()
            {
                self.set_inputs(files);
            }
            if self.inputs.is_empty() {
                ui.label(t(
                    "Choose a media file or select multiple files to pack into a ZIP archive.",
                ));
                return;
            }
            egui::ScrollArea::vertical().max_height(182.0).show_rows(
                ui,
                21.0,
                self.inputs.len(),
                |ui, rows| {
                    for path in &self.inputs[rows] {
                        ui.add(egui::Label::new(file_name(path)).truncate())
                            .on_hover_text(path.display().to_string());
                    }
                },
            );
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                for &profile in available_profiles(&self.inputs) {
                    ui.selectable_value(&mut self.operation, Some(profile), profile_label(profile));
                }
                ui.selectable_value(&mut self.operation, None, t("Pack as ZIP"));
            });
            if self.operation.is_some() && self.ffmpeg.is_none() {
                ui.horizontal(|ui| {
                    ui.label(t("FFmpeg is required for conversion and compression."));
                    if ui.button(t("Helpers...")).clicked() {
                        self.helpers
                            .get_or_insert_with(crate::helpers::Programs::new);
                    }
                });
            } else if ui.button(t("Save as...")).clicked() {
                self.start_job(rt, ui.ctx());
            }
        });
        if let Some(job) = &self.job {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Processing local files..."));
                if ui
                    .add_enabled(
                        !job.cancelled.load(Ordering::Relaxed),
                        egui::Button::new(t("Cancel")),
                    )
                    .clicked()
                {
                    job.cancelled.store(true, Ordering::Relaxed);
                }
            });
        }
        match &self.result {
            Some(Ok(path)) => {
                ui.horizontal(|ui| {
                    if ui.button(t("Open folder")).clicked() {
                        dialogs::show_in_folder(path);
                    }
                    ui.add(egui::Label::new(path.display().to_string()).truncate())
                        .on_hover_text(path.display().to_string());
                });
            }
            Some(Err(error)) => {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(error).color(crate::theme::colors().error),
                    )
                    .truncate(),
                )
                .on_hover_text(error);
            }
            None => {}
        }
    }

    fn start_job(&mut self, rt: &Handle, ctx: &Context) {
        let first = &self.inputs[0];
        let extension = self.operation.map_or("zip", Profile::extension);
        let stem = first.file_stem().unwrap_or_default().to_string_lossy();
        let suffix = match self.operation {
            Some(Profile::CompressedMp4 | Profile::CompressedJpeg) => t("compressed"),
            Some(_) => t("converted"),
            None => t("archive"),
        };
        let mut picker = rfd::FileDialog::new()
            .add_filter(extension.to_ascii_uppercase(), &[extension])
            .set_file_name(format!("{stem} - {suffix}.{extension}"));
        if let Some(parent) = first.parent() {
            picker = picker.set_directory(parent);
        }
        let Some(mut destination) = picker.save_file() else {
            return;
        };
        if destination.extension().is_none() {
            destination.set_extension(extension);
        }
        let inputs = self.inputs.clone();
        let operation = self.operation;
        let ffmpeg = self.ffmpeg.clone();
        self.result = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let result = worker(rt, ctx, move || {
            let cancelled = || flag.load(Ordering::Relaxed);
            match operation {
                Some(profile) => {
                    let tool =
                        ffmpeg.ok_or_else(|| std::io::Error::other("FFmpeg is unavailable."))?;
                    local_media::convert(&tool, &inputs[0], profile, &destination, cancelled)?;
                }
                None => local_media::pack(&inputs, &destination, cancelled)?,
            }
            Ok(destination)
        });
        self.job = Some(Job { result, cancelled });
    }
}

fn available_profiles(inputs: &[PathBuf]) -> &'static [Profile] {
    if let [input] = inputs {
        return match kind(input) {
            Some(Kind::Image) => &[Profile::Jpeg, Profile::CompressedJpeg],
            Some(Kind::Video) => &[Profile::Mp4, Profile::CompressedMp4, Profile::Mp3],
            Some(Kind::Audio) => &[Profile::Mp3],
            None => &[],
        };
    }
    &[]
}

fn profile_label(profile: Profile) -> &'static str {
    match profile {
        Profile::Mp4 => t("Convert to MP4"),
        Profile::CompressedMp4 => t("Compress video"),
        Profile::Mp3 => t("Convert to MP3"),
        Profile::Jpeg => t("Convert to JPEG"),
        Profile::CompressedJpeg => t("Compress image"),
    }
}

fn thumbnail(path: &Path, ffmpeg: Option<&Installed>) -> Option<egui::ColorImage> {
    use image::{ImageReader, Limits};

    let native = || {
        if kind(path) != Some(Kind::Image) {
            return None;
        }
        let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(96 * 1024 * 1024);
        reader.limits(limits);
        Some(reader.decode().ok()?.thumbnail(144, 96))
    };
    let pixels = native()
        .or_else(|| {
            let bytes = local_media::thumbnail(ffmpeg?, path).ok()?;
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()
        })?
        .into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_lists_existing_media_and_deduplicates_gallery_files() {
        let temp = tempfile::tempdir().unwrap();
        let gallery = temp.path().join("gallery");
        let album = gallery.join("album");
        std::fs::create_dir_all(&album).unwrap();
        let photo = album.join("Photo.JPG");
        let video = gallery.join("clip.mp4");
        for path in [&photo, &video, &album.join("caption.txt")] {
            std::fs::write(path, b"fixture").unwrap();
        }
        let entries = scan(vec![
            Source::File(photo),
            Source::File(gallery.join("missing.png")),
            Source::Gallery(gallery),
        ]);
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["clip.mp4", "Photo.JPG"]
        );
    }
}
