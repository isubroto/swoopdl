// Adapted for Swoopdl on 2026-12-21 from upstream 1783656 (GPL-3.0-or-later).
use crate::dialogs::Outcome;
use crate::i18n::t;
use crate::model::{Item, Status};
use sdl_remote::{Remote, What, client};

#[derive(Default)]
pub struct Dialog {
    visible: bool,
    target: Option<u64>,
    address: String,
    code: String,
    share_context: bool,
    pairing: Option<sdl_remote::Pending<Result<sdl_remote::Peer, client::Error>>>,
    job: Option<sdl_remote::Job>,
    message: String,
}

fn payload(item: &Item, share: bool) -> Result<What, &'static str> {
    if let Some(spec) = &item.torrent {
        let url = crate::torrents::magnet_of(&spec.hash).ok_or("No magnet link available.")?;
        return Ok(What::Address(client::Send {
            url,
            ..Default::default()
        }));
    }
    if item.status == Status::Complete && item.live.is_none() {
        return Ok(What::File {
            path: item.dest.clone(),
            name: item.file_name.clone(),
            origin: Some(item.url.origin().ascii_serialization()).filter(|s| s.starts_with("http")),
        });
    }
    if item.video.is_some()
        || item.gallery.is_some()
        || item.remote.is_some()
        || !matches!(item.url.scheme(), "http" | "https")
        || !item.url.username().is_empty()
        || item.url.password().is_some()
    {
        return Err("Finish the download before sending this file.");
    }
    let mut send = client::Send {
        url: item.url.to_string(),
        name: Some(item.file_name.clone()),
        ..Default::default()
    };
    if share {
        send.cookies = item.context.cookies.clone();
        send.referer = item.context.referer.clone();
        send.user_agent = item.context.user_agent.clone();
    }
    Ok(What::Address(send))
}

impl Dialog {
    pub fn manage(&mut self) {
        self.visible = true;
    }

    pub fn open(&mut self, id: u64) {
        if self.job.is_none() {
            self.target = Some(id);
            self.share_context = false;
            self.message.clear();
        }
        self.visible = true;
    }

    pub fn show(&mut self, ctx: &egui::Context, remote: &Remote, items: &[Item]) {
        if !self.visible {
            return;
        }
        let result = crate::dialogs::window(
            ctx,
            "send-to-device",
            "Send to device",
            [520.0, 460.0],
            false,
            crate::theme::colors().window,
            |ui, o| {
                let rect =
                    egui::Rect::from_min_size(o + egui::vec2(16., 16.), egui::vec2(488., 428.));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| self.body(ui, remote, items));
                    },
                );
                Outcome::<()>::Open
            },
        );
        if matches!(result, Outcome::Closed) {
            self.visible = false;
            self.code.clear();
        }
    }

    fn body(&mut self, ui: &mut egui::Ui, remote: &Remote, items: &[Item]) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
        if let Some(result) = self.pairing.as_ref().and_then(|p| p.lock().unwrap().take()) {
            self.pairing = None;
            self.message = match result {
                Ok(p) => format!("{} {}", t("Paired with"), p.name),
                Err(e) => send_error(&e),
            };
        }
        if let Some(job) = &self.job {
            let result = job.result.lock().unwrap().take();
            if let Some(result) = result {
                self.message = match result {
                    Ok(_) => format!("{} {}", t("Sent to"), job.peer_name),
                    Err(e) => send_error(&e),
                };
                self.job = None;
            } else {
                ui.heading(&job.peer_name);
                let bytes = job.done.load(std::sync::atomic::Ordering::Relaxed);
                ui.label(format!("{} {} bytes", t("Sending"), bytes));
                ui.small(t(
                    "Closing keeps the send running. Cancellation cannot undo a completed send.",
                ));
                if ui.button(t("Cancel")).clicked() {
                    job.cancel();
                }
                return;
            }
        }
        if !self.message.is_empty() {
            ui.strong(&self.message);
        }
        let item = items.iter().find(|i| Some(i.id) == self.target);
        if self.target.is_some() && item.is_none() {
            ui.label(t("Download removed."));
            return;
        }
        if let Some(i) = item {
            ui.heading(&i.file_name);
            match payload(i, false) {
                Ok(What::File { .. }) => {
                    ui.label(t("Send a copy of the finished file."));
                }
                Ok(What::Address(_)) => {
                    ui.label(t("Send the link. It may contain private access tokens."));
                    if i.torrent.is_none() {
                        ui.checkbox(
                            &mut self.share_context,
                            t("Include cookies, referrer and user agent (trusted devices only)"),
                        );
                    }
                }
                Err(e) => {
                    ui.label(t(e));
                    return;
                }
            }
        }
        ui.separator();
        ui.strong(t("Paired devices"));
        for peer in remote.peers() {
            ui.horizontal_wrapped(|ui| {
                ui.label(&peer.name);
                ui.small(&peer.url);
                if let Some(i) = item
                    && ui.button(t("Send")).clicked()
                    && let Ok(what) = payload(i, self.share_context)
                {
                    self.job = remote.send(&peer.id, what);
                    self.message.clear();
                }
                if ui.button(t("Forget")).clicked() {
                    remote.forget_peer(&peer.id);
                }
            });
        }
        ui.separator();
        ui.strong(t("Pair another device"));
        ui.label(t("On the receiving computer, enable Options → Remote and choose Pair a device. Select its address or enter it below."));
        ui.add_enabled_ui(self.pairing.is_none(), |ui| {
            for found in remote.found() {
                for url in found.urls {
                    if ui
                        .selectable_label(self.address == url, format!("{}  {url}", found.name))
                        .clicked()
                    {
                        self.address = url;
                    }
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.address).hint_text("https://192.168.1.2:8463"),
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.code)
                        .password(true)
                        .hint_text(t("Pairing code")),
                );
                if ui
                    .add_enabled(
                        !self.address.trim().is_empty() && !self.code.trim().is_empty(),
                        egui::Button::new(t("Pair")),
                    )
                    .clicked()
                {
                    self.pairing =
                        Some(remote.pair_with(self.address.trim(), self.code.trim(), None));
                    self.code.clear();
                    self.message = t("Pairing...").into();
                }
            });
        });
    }
}
fn send_error(e: &sdl_remote::client::Error) -> String {
    use sdl_remote::client::Error;
    let t = |s: &'static str| crate::i18n::t(s).to_owned();
    match e {
        // i18n: Send to device: why it was not sent: the address isn't on the local network
        Error::NotLocal => t("it is not on the local network."),
        // i18n: Send to device: why it was not sent: the paired device didn't answer
        Error::Unreachable => {
            t("it does not answer. Check that SDL runs there, on the same network.")
        }
        // i18n: Send to device: why it was not sent: the device's certificate is not the one it had when paired (another device may be pretending to be it)
        Error::CertChanged => {
            t("its certificate changed since it was paired. Pair it again if you trust it.")
        }
        // i18n: Send to device: why it was not sent: the device unpaired this computer
        Error::Unpaired => t("it unpaired this computer. Pair it again to send to it."),
        // i18n: Send to device: why it was not sent: not enough free space on the device
        Error::NoSpace => t("there is not enough free space on it."),
        // i18n: Send to device: why it was not sent: the file arrived damaged (its checksum differs)
        Error::Damaged => t("the file arrived damaged. Send it again."),
        // i18n: Send to device: why it was not sent: the pairing code was refused
        Error::WrongCode { .. } | Error::NoCode | Error::TooSoon => t("the code was refused."),
        Error::File(e) | Error::Refuses(e) | Error::Refused(e) => e.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Category;

    #[test]
    fn send_to_context_is_opt_in_and_completed_files_hide_url_secrets() {
        let mut item = Item::new(
            1,
            "https://example.org/file?secret=yes".parse().unwrap(),
            "copy.bin".into(),
            Category::General,
        );
        item.context.cookies = Some("session=private".into());
        let What::Address(public) = payload(&item, false).unwrap() else {
            panic!()
        };
        assert!(public.cookies.is_none());
        let What::Address(private) = payload(&item, true).unwrap() else {
            panic!()
        };
        assert_eq!(private.cookies, item.context.cookies);
        item.status = Status::Complete;
        let What::File { origin, path, .. } = payload(&item, true).unwrap() else {
            panic!()
        };
        assert_eq!(path, item.dest);
        assert_eq!(origin.as_deref(), Some("https://example.org"));
    }
}
