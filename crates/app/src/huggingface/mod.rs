//! Native Hub browser; metadata and transfers share Swoopdl's network settings.
mod hub;

use crate::dialogs::Outcome;
use crate::i18n::{fmt, t};
pub use hub::{Job, Preferences};
use hub::{Kind, Repo, RepoRef};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub struct Picked {
    pub root: PathBuf,
    pub job: Job,
    pub destination: PathBuf,
    pub size: Option<u64>,
    pub checksum: Option<sdl_engine::verify::Hash>,
}
pub struct Added {
    pub files: Vec<Picked>,
    pub start: bool,
}

pub enum Action {
    Prepare(Added),
    Enqueue(Added),
}

/// Validate the entire batch before changing the list. Existing identical jobs are idempotent;
/// conflicting names never get renamed because repository loaders rely on exact filenames.
pub fn validate_add(
    files: Vec<Picked>,
    items: &[(url::Url, PathBuf)],
    next_id: u64,
) -> Result<Vec<Picked>, String> {
    if files.len() > 10_000 || next_id.checked_add(files.len() as u64).is_none() {
        return Err(t("Too many files to add in one batch.").into());
    }
    let mut reserved: BTreeSet<_> = items
        .iter()
        .map(|(_, dest)| dest.to_string_lossy().to_lowercase())
        .collect();
    let mut accepted = Vec::new();
    for file in files {
        let url = file.job.url()?;
        if items
            .iter()
            .any(|(old_url, dest)| *old_url == url && *dest == file.destination)
        {
            continue;
        }
        if !reserved.insert(file.destination.to_string_lossy().to_lowercase()) {
            return Err(fmt(
                t("Destination already exists or is reserved: {path}"),
                &[("path", &file.destination.to_string_lossy())],
            ));
        }
        accepted.push(file);
    }
    Ok(accepted)
}

enum Message {
    LocalToken(String),
    Search(u64, Result<Vec<hub::Hit>, String>),
    Repository(u64, String, Result<Repo, String>),
    Folder(Option<PathBuf>),
    Prepared(u64, Result<Added, String>),
}

fn check_files(files: &[Picked], cancel: &CancellationToken) -> Result<(), String> {
    for file in files {
        if cancel.is_cancelled() {
            return Err(t("Cancelled").into());
        }
        // Reuse the guarded crawler's containment check. The user-chosen root may itself be a
        // link, but repository-controlled descendants cannot redirect writes outside it.
        let root = file
            .root
            .canonicalize()
            .unwrap_or_else(|_| file.root.clone());
        let relative = file
            .destination
            .strip_prefix(&file.root)
            .map_err(|_| t("Invalid repository file path.").to_owned())?;
        sdl_grabber::paths::checked_path(&root, relative).map_err(|_| {
            t("The repository destination contains an unsafe link or folder.").to_owned()
        })?;
        if file.destination.exists() {
            return Err(fmt(
                t("Destination already exists or is reserved: {path}"),
                &[("path", &file.destination.to_string_lossy())],
            ));
        }
    }
    Ok(())
}

pub struct Browser {
    pub open: bool,
    pub preferences: Preferences,
    query: String,
    revision: String,
    token: String,
    sessions: BTreeMap<String, String>,
    local_loading: bool,
    hits: Vec<hub::Hit>,
    repo: Option<(String, Repo)>,
    checked: BTreeSet<String>,
    filter: String,
    error: Option<String>,
    notice: Option<String>,
    active: Option<CancellationToken>,
    preparing: bool,
    generation: u64,
    ready: Option<Added>,
    last_server: String,
    tx: mpsc::Sender<Message>,
    rx: mpsc::Receiver<Message>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(cancel) = &self.active {
            cancel.cancel();
        }
    }
}

impl Browser {
    pub fn prepare(
        &mut self,
        added: Added,
        reservations: Vec<(url::Url, PathBuf)>,
        next_id: u64,
        rt: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) {
        self.cancel();
        self.error = None;
        self.preparing = true;
        let cancel = CancellationToken::new();
        self.active = Some(cancel.clone());
        let generation = self.generation;
        let out = self.tx.clone();
        let repaint = ctx.clone();
        rt.spawn_blocking(move || {
            let result = (|| {
                let files = validate_add(added.files, &reservations, next_id)?;
                check_files(&files, &cancel)?;
                Ok(Added {
                    files,
                    start: added.start,
                })
            })();
            let _ = out.send(Message::Prepared(generation, result));
            repaint.request_repaint();
        });
    }
    pub fn new(
        mut preferences: Preferences,
        downloads: &std::path::Path,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        if preferences.endpoint.is_empty() {
            preferences.endpoint =
                std::env::var("HF_ENDPOINT").unwrap_or_else(|_| hub::DEFAULT_ENDPOINT.into());
        }
        if preferences.folder.is_empty() {
            preferences.folder = downloads
                .join("Hugging Face")
                .to_string_lossy()
                .into_owned();
        }
        let (tx, rx) = mpsc::channel();
        let out = tx.clone();
        rt.spawn_blocking(move || {
            let _ = out.send(Message::LocalToken(hub::local_token()));
        });
        Self {
            last_server: preferences.endpoint.clone(),
            open: false,
            preferences,
            query: String::new(),
            revision: "main".into(),
            token: String::new(),
            sessions: BTreeMap::new(),
            local_loading: true,
            hits: Vec::new(),
            repo: None,
            checked: BTreeSet::new(),
            filter: String::new(),
            error: None,
            notice: None,
            active: None,
            preparing: false,
            generation: 0,
            ready: None,
            tx,
            rx,
        }
    }

    pub fn report(&mut self, result: Result<usize, String>) {
        match result {
            Ok(count) => {
                self.notice = Some(fmt(
                    t("Added {count} files to the Hugging Face queue."),
                    &[("count", &count.to_string())],
                ));
                self.error = None;
            }
            Err(e) => {
                self.error = Some(e);
                self.notice = None;
            }
        }
    }

    pub fn saved_preferences(&self, previous: &Preferences) -> Preferences {
        let mut preferences = self.preferences.clone();
        // Do not persist half-typed servers or URLs containing pasted credentials.
        preferences.endpoint = hub::endpoint(&preferences.endpoint)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|_| previous.endpoint.clone());
        preferences
    }

    pub fn headers(&self, job: &Job, url: &url::Url) -> Result<reqwest::header::HeaderMap, String> {
        if job.url()? != *url {
            return Err(t(
                "A Hub download cannot change its repository URL. Add it again from Hugging Face.",
            )
            .into());
        }
        let origin = hub::endpoint(&job.endpoint)?.origin().ascii_serialization();
        let token = self.sessions.get(&origin).map(String::as_str).unwrap_or("");
        if job.needs_token && token.is_empty() {
            return Err(t(
                "Open Hugging Face and supply a read token for this download's Hub server.",
            )
            .into());
        }
        hub::authorization(token)
    }

    pub fn credentials_pending(&self, job: &Job) -> bool {
        self.local_loading
            && job.needs_token
            && hub::endpoint(&job.endpoint)
                .is_ok_and(|url| url.origin().ascii_serialization() == hub::DEFAULT_ENDPOINT)
            && !self.sessions.contains_key(hub::DEFAULT_ENDPOINT)
    }

    /// Called by the app clock too: credentials and prepared batches must progress minimized.
    pub fn tick(&mut self) -> Option<Added> {
        self.poll();
        self.ready.take()
    }

    fn session(&self, server: &str) -> Result<String, String> {
        let origin = hub::endpoint(server)?.origin().ascii_serialization();
        Ok(self.sessions.get(&origin).cloned().unwrap_or_default())
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.active.take() {
            cancel.cancel();
        }
        self.generation = self.generation.wrapping_add(1);
        self.ready = None;
    }

    fn poll(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Prepared(generation, result) if generation == self.generation => {
                    self.active = None;
                    match result {
                        Ok(added) => self.ready = Some(added),
                        Err(e) => self.error = Some(e),
                    }
                }
                Message::LocalToken(token) => {
                    self.local_loading = false;
                    self.sessions
                        .entry(hub::DEFAULT_ENDPOINT.into())
                        .or_insert(token);
                }
                Message::Search(generation, result) if generation == self.generation => {
                    self.active = None;
                    match result {
                        Ok(hits) => {
                            self.notice = hits.is_empty().then(|| t("No matching repositories. Try another name or open a repository ID.").to_owned());
                            self.hits = hits;
                            self.repo = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Message::Repository(generation, server, result)
                    if generation == self.generation =>
                {
                    self.active = None;
                    match result {
                        Ok(repo) => {
                            self.preferences.kind = repo.reference.kind;
                            self.checked = hub::suggested(
                                &repo.files,
                                repo.reference.kind,
                                repo.reference.path.as_deref(),
                            );
                            self.repo = Some((server, repo));
                            self.filter.clear();
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Message::Folder(Some(folder)) => {
                    self.preferences.folder = folder.to_string_lossy().into_owned()
                }
                _ => {}
            }
        }
    }

    fn request(
        &mut self,
        open_repo: bool,
        rt: &tokio::runtime::Handle,
        options: sdl_engine::Options,
        ctx: &egui::Context,
    ) {
        self.preparing = false;
        let server = self.preferences.endpoint.trim().to_owned();
        let token = match self.session(&server) {
            Ok(token) => token,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let reference = if open_repo {
            match RepoRef::parse(&self.query, self.preferences.kind, &server) {
                Ok(mut r) => {
                    if !self.query.contains("://") {
                        r.revision = self.revision.trim().to_owned();
                    }
                    if r.revision.is_empty()
                        || r.revision.len() > 256
                        || r.revision.chars().any(char::is_control)
                    {
                        self.error = Some(t("Enter a valid repository revision.").into());
                        return;
                    }
                    Some(r)
                }
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        } else {
            None
        };
        self.cancel();
        self.error = None;
        self.notice = None;
        let cancel = CancellationToken::new();
        self.active = Some(cancel.clone());
        let generation = self.generation;
        let out = self.tx.clone();
        let repaint = ctx.clone();
        let query = self.query.clone();
        let kind = self.preferences.kind;
        rt.spawn(async move {
            let work = async {
                if let Some(reference) = reference {
                    let result = hub::repository(&server, reference, &token, &options).await;
                    let _ = out.send(Message::Repository(generation, server, result));
                } else {
                    let result = hub::search(&server, kind, &query, &token, &options).await;
                    let _ = out.send(Message::Search(generation, result));
                }
            };
            tokio::select! { _ = cancel.cancelled() => {}, _ = work => {} }
            repaint.request_repaint();
        });
    }

    fn picked(&self, start: bool) -> Result<Added, String> {
        let (server, repo) = self
            .repo
            .as_ref()
            .ok_or_else(|| t("Open a repository first.").to_owned())?;
        let mut files = Vec::new();
        let mut destinations = BTreeSet::new();
        let root = PathBuf::from(self.preferences.folder.trim());
        for file in repo.files.iter().filter(|f| self.checked.contains(&f.path)) {
            let destination = hub::destination(
                &root,
                &repo.reference,
                &file.path,
                self.preferences.lm_studio,
            )?;
            if !destinations.insert(destination.to_string_lossy().to_lowercase()) {
                return Err(t("Selected files would use the same destination. Choose a different folder layout.").into());
            }
            files.push(Picked {
                root: root.clone(),
                job: Job {
                    endpoint: server.clone(),
                    repository: repo.reference.clone(),
                    path: file.path.clone(),
                    needs_token: repo.gated || repo.private || !self.session(server)?.is_empty(),
                },
                destination,
                size: file.size,
                checksum: file.sha256.clone(),
            });
        }
        if files.is_empty() {
            return Err(t("Check at least one file.").into());
        }
        // Metadata/configuration files precede the large weight shards in the normal queue.
        files.sort_by_key(|f| (f.size.unwrap_or(u64::MAX) > 64 << 20, f.job.path.clone()));
        Ok(Added { files, start })
    }

    pub fn preview(&mut self) {
        let reference = RepoRef {
            kind: Kind::Model,
            id: "Qwen/Qwen3-8B-GGUF".into(),
            revision: "a".repeat(40),
            path: None,
        };
        let files = ["Qwen3-8B-Q4_K_M.gguf", "Qwen3-8B-Q8_0.gguf", "README.md"]
            .into_iter()
            .enumerate()
            .map(|(i, path)| hub::RepoFile {
                path: path.into(),
                size: Some(if i == 0 {
                    5_030_000_000
                } else if i == 1 {
                    8_710_000_000
                } else {
                    8192
                }),
                sha256: (i < 2).then(|| sdl_engine::verify::Hash::parse(&"ab".repeat(32)).unwrap()),
            })
            .collect();
        let repo = Repo {
            reference,
            files,
            gated: false,
            private: false,
        };
        self.checked = hub::suggested(&repo.files, Kind::Model, None);
        self.repo = Some((hub::DEFAULT_ENDPOINT.into(), repo));
        self.open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        options: sdl_engine::Options,
    ) -> Option<Action> {
        self.poll();
        if !self.open {
            return None;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        let mut added = None;
        let result = crate::dialogs::window(
            ctx,
            "huggingface",
            "Hugging Face",
            [1000.0, 720.0],
            true,
            crate::theme::colors().window,
            |ui, origin| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(origin + egui::vec2(16.0, 12.0), egui::vec2(968.0, 696.0))).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                egui::ScrollArea::vertical().id_salt("hf-workspace").max_height(688.0).show(ui, |ui| {
                ui.set_width(948.0);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
                ui.heading(t("Hugging Face"));
                ui.label(t("Find models and datasets. Review files, then download through your regular queue."));
                ui.separator();
                let busy = self.active.is_some();
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for kind in [Kind::Model, Kind::Dataset] {
                            if ui.selectable_value(&mut self.preferences.kind, kind, kind.label()).changed() { self.hits.clear(); self.repo = None; }
                        }
                        let label = ui.label(t("Repository or search"));
                        let entry = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(370.0)).labelled_by(label.id);
                        if ui.button(t("Search")).clicked() || entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.request(false, rt, options.clone(), ctx);
                        }
                        if ui.button(t("Open repository")).clicked() { self.request(true, rt, options.clone(), ctx); }
                    });
                });
                ui.collapsing(t("Server, access token and revision"), |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let label = ui.label(t("Hub server"));
                            ui.add(egui::TextEdit::singleline(&mut self.preferences.endpoint).desired_width(290.0)).labelled_by(label.id);
                            if ui.button(t("Official server")).clicked() { self.preferences.endpoint = hub::DEFAULT_ENDPOINT.into(); }
                            if ui.button(t("Mirror")).clicked() { self.preferences.endpoint = hub::MIRROR_ENDPOINT.into(); }
                            let label = ui.label(t("Revision"));
                            ui.add(egui::TextEdit::singleline(&mut self.revision).desired_width(100.0)).labelled_by(label.id);
                        });
                        if self.last_server != self.preferences.endpoint {
                            self.token.clear(); self.hits.clear(); self.repo = None; self.checked.clear();
                            self.last_server = self.preferences.endpoint.clone();
                        }
                        ui.horizontal_wrapped(|ui| {
                            let label = ui.label(t("Read token"));
                            ui.add(egui::TextEdit::singleline(&mut self.token).password(true).desired_width(290.0)).labelled_by(label.id);
                            if ui.button(t("Use token for this server")).clicked() {
                                match hub::endpoint(&self.preferences.endpoint).and_then(|url| hub::authorization(&self.token).map(|_| url)) {
                                    Ok(url) => { self.sessions.insert(url.origin().ascii_serialization(), std::mem::take(&mut self.token)); self.error = None; }
                                    Err(e) => self.error = Some(e),
                                }
                            }
                            if ui.button(t("Forget token")).clicked() {
                                if let Ok(url) = hub::endpoint(&self.preferences.endpoint) { self.sessions.insert(url.origin().ascii_serialization(), String::new()); }
                                self.token.clear();
                            }
                            ui.label(if self.session(&self.preferences.endpoint).is_ok_and(|s| !s.is_empty()) { t("Token ready") } else { t("Public access") });
                        });
                        ui.small(t("Tokens stay in this session and are sent only to the selected server. HF_TOKEN and hf auth login apply to the official server."));
                        ui.hyperlink_to(t("Manage read tokens"), "https://huggingface.co/settings/tokens");
                    });
                });
                if busy {
                    ui.horizontal(|ui| { ui.spinner(); ui.label(if self.preparing { t("Checking download destinations...") } else { t("Loading Hub metadata...") }); if ui.button(t("Cancel")).clicked() { self.cancel(); } });
                }
                if let Some(error) = &self.error { ui.colored_label(crate::theme::colors().error, error); }
                if let Some(notice) = &self.notice { ui.label(notice); }
                if self.repo.is_some() { self.files_view(ui, &mut added); }
                else if !self.hits.is_empty() {
                    ui.label(t("Top 30 matches by downloads. Open a repository to inspect its files."));
                    let mut selected = None;
                    egui::ScrollArea::vertical().max_height(350.0).show_rows(ui, 32.0, self.hits.len(), |ui, range| {
                        for index in range {
                            let hit = &self.hits[index];
                            ui.horizontal(|ui| {
                                if ui.add_enabled(!busy, egui::Button::new(&hit.id)).clicked() { selected = Some(hit.id.clone()); }
                                ui.label(format!("{} {}", hit.downloads, t("downloads")));
                            });
                        }
                    });
                    if let Some(id) = selected { self.query = id; self.request(true, rt, options.clone(), ctx); }
                } else if !busy {
                    egui::Frame::group(ui.style()).inner_margin(24.0).show(ui, |ui| {
                        ui.strong(t("Your next model starts here"));
                        ui.label(t("Search by name, or paste a Hugging Face model or dataset link. No account needed for public files."));
                    });
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(t("Save to"));
                    ui.add(egui::TextEdit::singleline(&mut self.preferences.folder).desired_width(520.0)).labelled_by(label.id);
                    if ui.button(t("Browse...")).clicked() {
                        let out = self.tx.clone(); let repaint = ctx.clone();
                        rt.spawn_blocking(move || { let _ = out.send(Message::Folder(rfd::FileDialog::new().pick_folder())); repaint.request_repaint(); });
                    }
                    if ui.checkbox(&mut self.preferences.lm_studio, t("LM Studio")).changed() && self.preferences.lm_studio && let Some(folder) = hub::lm_studio_folder() {
                        self.preferences.folder = folder.to_string_lossy().into_owned();
                    }
                });
                ui.small(if self.preferences.lm_studio { t("LM Studio: GGUF files go into publisher/repository folders. Choose your LM Studio models folder above.") } else { t("Repository folders and file paths are preserved. Datasets use a separate datasets folder.") });
                ui.horizontal(|ui| { if ui.button(t("Close")).clicked() { self.open = false; } });
                });
            });
                Outcome::<()>::Open
            },
        );
        if matches!(result, Outcome::Closed) || !self.open {
            self.open = false;
            self.token.clear();
            self.cancel();
        }
        self.ready
            .take()
            .map(Action::Enqueue)
            .or_else(|| added.map(Action::Prepare))
    }

    fn files_view(&mut self, ui: &mut egui::Ui, added: &mut Option<Added>) {
        let (server, repo) = self.repo.as_ref().unwrap();
        ui.horizontal_wrapped(|ui| {
            ui.strong(&repo.reference.id);
            ui.label(if repo.private {
                t("Private repository")
            } else if repo.gated {
                t("Gated repository")
            } else {
                t("Public repository")
            });
            ui.small(format!(
                "{} · {}",
                server,
                &repo.reference.revision[..12.min(repo.reference.revision.len())]
            ));
        });
        let variants = hub::variants(&repo.files);
        let all_weights: BTreeSet<_> = variants
            .iter()
            .flat_map(|v| v.paths.iter().cloned())
            .collect();
        let selected_weights: BTreeSet<_> =
            self.checked.intersection(&all_weights).cloned().collect();
        ui.horizontal_wrapped(|ui| {
            if !variants.is_empty() {
                let label = variants
                    .iter()
                    .find(|v| v.paths == selected_weights)
                    .map(|v| v.label.as_str())
                    .unwrap_or(t("Custom selection"));
                egui::ComboBox::from_id_salt("hf-variant")
                    .truncate()
                    .selected_text(label)
                    .width(290.0)
                    .show_ui(ui, |ui| {
                        for variant in &variants {
                            if ui
                                .selectable_label(
                                    variant.paths.is_subset(&self.checked),
                                    format!(
                                        "{} ({})",
                                        variant.label,
                                        crate::model::size(variant.bytes)
                                    ),
                                )
                                .clicked()
                            {
                                self.checked = variant.paths.clone();
                                self.checked.extend(
                                    hub::suggested(&repo.files, repo.reference.kind, None)
                                        .difference(&all_weights)
                                        .cloned(),
                                );
                            }
                        }
                    });
            }
            if ui.button(t("Suggested files")).clicked() {
                self.checked = hub::suggested(
                    &repo.files,
                    repo.reference.kind,
                    repo.reference.path.as_deref(),
                );
            }
            if ui.button(t("Check All")).clicked() {
                self.checked = repo.files.iter().map(|f| f.path.clone()).collect();
            }
            if ui.button(t("Uncheck All")).clicked() {
                self.checked.clear();
            }
            let label = ui.label(t("Filter files"));
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(180.0))
                .labelled_by(label.id);
        });
        let filter = self.filter.to_lowercase();
        let rows: Vec<_> = repo
            .files
            .iter()
            .filter(|f| f.path.to_lowercase().contains(&filter))
            .collect();
        egui_extras::TableBuilder::new(ui)
            .id_salt("hf-files")
            .striped(true)
            .column(egui_extras::Column::remainder().at_least(240.0).clip(true))
            .column(egui_extras::Column::exact(110.0))
            .column(egui_extras::Column::exact(150.0))
            .max_scroll_height(280.0)
            .header(25.0, |mut header| {
                header.col(|ui| {
                    ui.strong(t("File"));
                });
                header.col(|ui| {
                    ui.strong(t("Size"));
                });
                header.col(|ui| {
                    ui.strong(t("Verification"));
                });
            })
            .body(|body| {
                body.rows(28.0, rows.len(), |mut row| {
                    let file = rows[row.index()];
                    row.col(|ui| {
                        let mut checked = self.checked.contains(&file.path);
                        if ui
                            .checkbox(&mut checked, &file.path)
                            .on_hover_text(&file.path)
                            .changed()
                        {
                            if checked {
                                self.checked.insert(file.path.clone());
                            } else {
                                self.checked.remove(&file.path);
                            }
                        }
                    });
                    row.col(|ui| {
                        ui.label(
                            file.size
                                .map_or_else(|| t("Unknown").into(), crate::model::size),
                        );
                    });
                    row.col(|ui| {
                        let label = ui.label(if file.sha256.is_some() {
                            t("SHA-256 on finish")
                        } else {
                            t("No SHA-256 published")
                        });
                        if let Some(hash) = &file.sha256 {
                            label.on_hover_text(hash.display());
                        }
                    });
                });
            });
        let selected: Vec<_> = repo
            .files
            .iter()
            .filter(|f| self.checked.contains(&f.path))
            .collect();
        let bytes = selected
            .iter()
            .fold(0u64, |total, f| total.saturating_add(f.size.unwrap_or(0)));
        let count = selected.len();
        let unknown = selected.iter().any(|f| f.size.is_none());
        ui.horizontal_wrapped(|ui| {
            ui.strong(fmt(t("{count} checked"), &[("count", &count.to_string())]));
            ui.label(crate::model::size(bytes));
            if unknown {
                ui.label(t("Some sizes are unknown"));
            }
            for (label, start) in [(t("Download checked"), true), (t("Add to queue"), false)] {
                let button = if start {
                    egui::Button::new(
                        egui::RichText::new(label).color(crate::theme::colors().button_accent_text),
                    )
                    .fill(crate::theme::colors().button_accent)
                } else {
                    egui::Button::new(label)
                };
                if ui
                    .add_enabled(count > 0 && self.active.is_none(), button)
                    .clicked()
                {
                    match self.picked(start) {
                        Ok(picked) => *added = Some(picked),
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(server: &str) -> Job {
        Job {
            endpoint: server.into(),
            repository: RepoRef {
                kind: Kind::Model,
                id: "owner/model".into(),
                revision: "ab".repeat(20),
                path: None,
            },
            path: "model.gguf".into(),
            needs_token: true,
        }
    }

    #[tokio::test]
    async fn authorization_is_scoped_to_original_origin_and_download_url() {
        let folder = tempfile::tempdir().unwrap();
        let mut browser = Browser::new(
            Preferences::default(),
            folder.path(),
            &tokio::runtime::Handle::current(),
        );
        browser.sessions.clear();
        browser
            .sessions
            .insert(hub::DEFAULT_ENDPOINT.into(), "hf_fixture_secret".into());
        let official = job(hub::DEFAULT_ENDPOINT);
        let headers = browser
            .headers(&official, &official.url().unwrap())
            .unwrap();
        assert_eq!(
            headers[reqwest::header::AUTHORIZATION],
            "Bearer hf_fixture_secret"
        );
        assert!(
            browser
                .headers(
                    &job(hub::MIRROR_ENDPOINT),
                    &job(hub::MIRROR_ENDPOINT).url().unwrap()
                )
                .is_err()
        );
        assert!(
            browser
                .headers(&official, &"https://evil.test/model.gguf".parse().unwrap())
                .is_err()
        );
        browser.preferences.endpoint = "https://user:password@huggingface.co/?token=secret".into();
        let saved = browser.saved_preferences(&Preferences::default());
        let json = serde_json::to_string(&saved).unwrap();
        assert!(
            !json.contains("password") && !json.contains("secret") && !json.contains("hf_fixture")
        );
        browser
            .sessions
            .insert(hub::DEFAULT_ENDPOINT.into(), String::new());
        assert!(
            browser
                .headers(&official, &official.url().unwrap())
                .is_err()
        );
    }

    fn picked(root: &std::path::Path, path: &str) -> Picked {
        let mut job = job(hub::DEFAULT_ENDPOINT);
        job.path = path.into();
        Picked {
            root: root.to_path_buf(),
            destination: hub::destination(root, &job.repository, path, false).unwrap(),
            job,
            size: Some(123),
            checksum: sdl_engine::verify::Hash::parse(&"ab".repeat(32)),
        }
    }

    #[test]
    fn queue_batches_are_idempotent_and_preserve_commit_and_checksum_on_restart() {
        let root = tempfile::tempdir().unwrap();
        let file = picked(root.path(), "model.gguf");
        let mut item = crate::model::Item::new(
            1,
            file.job.url().unwrap(),
            file.destination,
            crate::model::Category::General,
        );
        item.huggingface = Some(file.job);
        item.checksum = file.checksum;
        let json = serde_json::to_string(&item).unwrap();
        assert!(!json.contains("Bearer") && !json.contains("hf_fixture"));
        let restored: crate::model::Item = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.huggingface, item.huggingface);
        assert_eq!(restored.checksum, item.checksum);
        assert!(
            validate_add(
                vec![picked(root.path(), "model.gguf")],
                &[(restored.url, restored.dest)],
                2
            )
            .unwrap()
            .is_empty()
        );
        let occupied = picked(root.path(), "occupied.gguf");
        std::fs::create_dir_all(occupied.destination.parent().unwrap()).unwrap();
        std::fs::write(&occupied.destination, b"existing").unwrap();
        assert!(
            check_files(
                &[picked(root.path(), "new.gguf"), occupied],
                &CancellationToken::new()
            )
            .is_err()
        );
        assert!(
            validate_add(
                vec![
                    picked(root.path(), "new.gguf"),
                    picked(root.path(), "new.gguf")
                ],
                &[],
                1
            )
            .is_err()
        );
        assert!(validate_add(vec![picked(root.path(), "new.gguf")], &[], u64::MAX).is_err());
    }

    #[tokio::test]
    async fn cancelled_preparation_cannot_enqueue_a_late_result() {
        let root = tempfile::tempdir().unwrap();
        let mut browser = Browser::new(
            Preferences::default(),
            root.path(),
            &tokio::runtime::Handle::current(),
        );
        let old = browser.generation;
        browser.cancel();
        browser
            .tx
            .send(Message::Prepared(
                old,
                Ok(Added {
                    files: vec![picked(root.path(), "model.gguf")],
                    start: true,
                }),
            ))
            .unwrap();
        browser.poll();
        assert!(browser.ready.is_none());
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(check_files(&[picked(root.path(), "model.gguf")], &cancel).is_err());
    }

    #[tokio::test]
    async fn background_clock_resolves_credentials_and_prepared_batches_without_a_window() {
        let root = tempfile::tempdir().unwrap();
        let mut browser = Browser::new(
            Preferences::default(),
            root.path(),
            &tokio::runtime::Handle::current(),
        );
        // Isolate from the machine's real local credential worker.
        let (tx, rx) = mpsc::channel();
        browser.tx = tx;
        browser.rx = rx;
        browser.sessions.clear();
        let original = job(hub::DEFAULT_ENDPOINT);
        assert!(browser.credentials_pending(&original));
        assert!(!browser.credentials_pending(&job(hub::MIRROR_ENDPOINT)));
        browser
            .tx
            .send(Message::LocalToken("hf_fixture".into()))
            .unwrap();
        assert!(browser.tick().is_none());
        assert!(!browser.credentials_pending(&original));
        assert!(
            browser
                .headers(&original, &original.url().unwrap())
                .unwrap()
                .contains_key(reqwest::header::AUTHORIZATION)
        );
        browser
            .tx
            .send(Message::Prepared(
                browser.generation,
                Ok(Added {
                    files: vec![picked(root.path(), "model.gguf")],
                    start: true,
                }),
            ))
            .unwrap();
        assert!(!browser.open);
        assert_eq!(browser.tick().unwrap().files.len(), 1);
        assert!(
            browser.tick().is_none(),
            "A prepared batch is delivered exactly once"
        );
    }

    #[cfg(unix)]
    #[test]
    fn repository_subfolder_symlinks_cannot_escape_the_chosen_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("owner")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("owner/model")).unwrap();
        assert!(
            check_files(
                &[picked(root.path(), "model.gguf")],
                &CancellationToken::new()
            )
            .is_err()
        );
        assert!(!outside.path().join("model.gguf").exists());
    }
}
