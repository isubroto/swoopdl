// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted by Swoopdl on 2026-12-28 from upstream 06d7ec44. See docs/upstream-code-reuse.md.

use crate::model::{Item, Job, Status, size};
use sdl_tools::video::preview::Source;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tempfile::NamedTempFile;

pub fn fitted(w: u32, h: u32, px: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= px || long == 0 {
        return (w, h);
    }
    let s = px as f64 / long as f64;
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

enum Ready {
    Image(egui::ColorImage),
    Media(NamedTempFile),
}
#[derive(Default)]
pub struct Pane {
    key: Option<(u64, PathBuf, bool)>,
    pending: Option<mpsc::Receiver<Result<Ready, String>>>,
    stop: Arc<AtomicBool>,
    image: Option<egui::TextureHandle>,
    playing: Option<NamedTempFile>,
    message: String,
}
impl Drop for Pane {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn thumbnail(path: PathBuf) -> Result<Ready, String> {
    let mut r = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 << 20);
    r.limits(limits);
    let img = r.decode().map_err(|e| e.to_string())?;
    let (w, h) = fitted(img.width(), img.height(), 400);
    let rgba = img.thumbnail(w, h).to_rgba8();
    Ok(Ready::Image(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        &rgba,
    )))
}

fn source(item: &Item) -> Option<Source> {
    match &item.live.as_ref()?.dl {
        Job::File(_) => Source::partial(item.snap.as_ref()?),
        Job::Video { job, .. } => job.progress().preview,
        _ => None,
    }
}
impl Pane {
    fn start(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(&AtomicBool) -> Result<Ready, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let stop = self.stop.clone();
        self.message.clear();
        match std::thread::Builder::new()
            .name("sdl-preview".into())
            .spawn(move || {
                let _ = tx.send(work(&stop));
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.message = e.to_string(),
        }
    }
    fn poll(&mut self, ui: &egui::Ui) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => self.message = "Preview interrupted".into(),
            Ok(Err(e)) => self.message = e,
            Ok(Ok(Ready::Image(img))) => {
                self.image = Some(ui.ctx().load_texture("preview", img, Default::default()))
            }
            Ok(Ok(Ready::Media(file))) => match open::that_detached(file.path()) {
                Ok(()) => {
                    self.playing = Some(file);
                    self.message =
                        "Opened in your default player. Play again for a newer sample.".into();
                }
                Err(e) => self.message = e.to_string(),
            },
        }
        self.pending = None;
    }
    pub fn show(&mut self, ui: &mut egui::Ui, list: &mut egui::Rect, item: Option<&Item>) -> bool {
        let key = item.map(|i| (i.id, i.dest.clone(), i.status == Status::Complete));
        if key != self.key {
            *self = Self::default();
            self.key = key;
            if let Some((_, path, true)) = &self.key {
                let path = path.clone();
                let ext = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                    self.start(ui.ctx(), move |_| thumbnail(path));
                }
            }
        }
        let mut rect = *list;
        if rect.width() >= 420.0 {
            rect.min.x = rect.right() - (rect.width() - 240.0).min(260.0);
            list.max.x = rect.left() - 4.0;
        } else {
            rect.min.y = rect.bottom() - rect.height().min(360.0) * 0.5;
            list.max.y = rect.top() - 4.0;
        }
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink(10.0))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let ui = &mut child;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.strong("Preview");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.small_button("Close").clicked();
            });
        });
        ui.separator();
        let Some(i) = item else {
            ui.label("Select one download to preview.");
            return close;
        };
        self.poll(ui);
        egui::ScrollArea::vertical().show(ui,|ui|{
 ui.label(egui::RichText::new(&i.file_name).strong());
 ui.label(format!("{} / {}",size(i.downloaded),i.size.map(size).unwrap_or_else(||"Unknown".into())));
 if let Some(img)=&self.image{
 ui.add(egui::Image::new(img).max_width(ui.available_width()));
 }
 if i.status==Status::Complete{
 if ui.button("Open file").clicked(){crate::dialogs::open_file(&i.dest);}
 }else if let Some(src)=source(i){
 if ui.add_enabled(self.pending.is_none(),egui::Button::new("Play preview")).clicked(){
 self.start(ui.ctx(),move |stop|src.snapshot(stop).map(Ready::Media).map_err(|e|e.to_string()));
 }
 ui.small("Plays up to 128 MiB from the start. Separate audio tracks stay silent. Some files need more data.");
 }else{ui.label("No playable data available yet.");}
 if self.pending.is_some(){ui.spinner();}
 if !self.message.is_empty(){ui.label(&self.message);}
 ui.separator();
 ui.small(i.dest.to_string_lossy());
 });
        close
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_thumbnail_bounds() {
        assert_eq!(fitted(1000, 1, 200), (200, 1));
        assert_eq!(fitted(40, 60, 200), (40, 60));
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("image.png");
        image::RgbImage::new(800, 400).save(&path).unwrap();
        let Ready::Image(img) = thumbnail(path).unwrap() else {
            panic!()
        };
        assert_eq!(img.size, [400, 200]);
    }
}
