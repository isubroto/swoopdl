//! Portable preferences and queue definitions. The list file remains the local store.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::i18n::t;
use crate::model::{BuiltinEdit, CustomCategory};
use crate::queue::{Queue, Schedule, TurnOff};
use crate::settings::Settings;

const FORMAT: &str = "swoopdl-settings";
const VERSION: u32 = 1;
const MAX_BYTES: usize = 8 * 1024 * 1024;

// Opt in field by field. Serializing Settings directly would invoke credential storage.
macro_rules! portable_fields {
    ($name:ident, $source:ty { $( $(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $name { $($(#[$attr])* $field: $ty),* }

        impl $name {
            fn capture(source: &$source) -> Self {
                Self { $($field: source.$field.to_owned()),* }
            }

            fn apply(self, target: &mut $source) {
                $(target.$field = self.$field;)*
            }
        }
    };
}

fn default_hold_popups() -> bool {
    true
}

fn default_balance_by_speed() -> bool {
    true
}

portable_fields!(Preferences, Settings {
    speed_limit_on: bool,
    speed_limit_kb: u64,
    limiter_on_startup: bool,
    global_limit_on: bool,
    global_limit_kb: u64,
    global_only_active: bool,
    max_connections: u32,
    many_connections: bool,
    #[serde(default = "default_balance_by_speed")]
    balance_by_speed: bool,
    show_complete: bool,
        #[serde(default = "default_hold_popups")]
        hold_popups: bool,
    double_click_open: bool,
    confirm_delete: bool,
    delete_files_too: bool,
    show_categories: bool,
    #[serde(default)]
    show_preview: bool,
    compact_workspace: bool,
    compact_rows: bool,
    dark_mode_support: bool,
    always_dark: bool,
    interface_size: u16,
    language: Option<String>,
    limits_on: bool,
    limits_mb: u32,
    limits_hours: u32,
    limits_warn: bool,
    clipboard_autostart: bool,
    minimize_to_tray: bool,
    close_to_tray: bool,
    auto_types: String,
    excluded_sites: String,
    video_panel: bool,
    video_panel_sites: String,
    capture_opened: bool,
    capture_min_kb: u64,
    regional: crate::regional::Regional,
    category_dirs: Vec<(String, String)>,
    change_folder_on_last: bool,
    set_creation_date: bool,
    show_start_dialog: bool,
    only_add_to_queue: bool,
    start_immediately: bool,
    queue_panel_later: bool,
    queue_panel_batch: bool,
    ignore_mtime: bool,
    duplicate_action: u8,
    user_agent: String,
    conn_exceptions: Vec<(String, u32)>,
    ftp_passive: bool,
    torrent_keep_sharing: bool,
    torrent_dht: bool,
    torrent_lsd: bool,
    torrent_encryption: sdl_torrent::Encryption,
    torrent_web_seeds: bool,
    torrent_stop_idle: bool,
    torrent_upload_on: bool,
    torrent_upload_kb: u64,
    torrent_stop_ratio_on: bool,
    torrent_stop_ratio: u32,
    torrent_stop_minutes_on: bool,
    torrent_stop_minutes: u32,
    update_check: bool,
    builtin_categories: Vec<BuiltinEdit>,
    video_subs: sdl_tools::video::Subs,
    extract_auto: bool,
    extract_delete: bool,
    extract_subfolder: u8,
    grabber_check: bool,
    grabber_hide_pages: bool,
});

portable_fields!(QueueSchedule, Schedule {
    start_on_startup: bool,
    start_at: Option<(u8, u8, u8)>,
    days: [bool; 7],
    stop_at: Option<(u8, u8, u8)>,
    retries: Option<u32>,
    once: Option<(i32, u32, u32)>,
    hang_up: bool,
    exit_when_done: bool,
    turn_off: Option<TurnOff>,
    force_close: bool,
    wake: bool,
});

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueDefinition {
    name: String,
    sync: bool,
    files_at_once: u32,
    speed_limit_kib: Option<u32>,
    schedule: QueueSchedule,
}

impl From<&Queue> for QueueDefinition {
    fn from(queue: &Queue) -> Self {
        Self {
            name: queue.name.clone(),
            sync: queue.sync,
            files_at_once: queue.files_at_once,
            speed_limit_kib: queue.speed_limit_kib,
            schedule: QueueSchedule::capture(&queue.schedule),
        }
    }
}

// Category IDs belong to each machine's download list.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryDefinition {
    name: String,
    types: String,
    folder: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    format: String,
    version: u32,
    settings: Preferences,
    theme: Option<String>,
    categories: Vec<CategoryDefinition>,
    queues: Vec<QueueDefinition>,
}

fn encode(settings: &Settings, queues: &[Queue]) -> io::Result<Vec<u8>> {
    let backup = Backup {
        format: FORMAT.into(),
        version: VERSION,
        settings: Preferences::capture(settings),
        theme: portable_theme(&settings.theme).then(|| settings.theme.clone()),
        categories: settings
            .custom_categories
            .iter()
            .map(|category| CategoryDefinition {
                name: category.name.clone(),
                types: category.types.clone(),
                folder: category.folder.clone(),
            })
            .collect(),
        queues: queues
            .iter()
            .filter(|queue| !queue.creator_downloads)
            .map(QueueDefinition::from)
            .collect(),
    };
    backup.validate()?;
    let bytes = serde_json::to_vec_pretty(&backup).map_err(|_| invalid())?;
    check_size(bytes.len())?;
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> io::Result<Backup> {
    check_size(bytes.len())?;
    let backup: Backup = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    backup.validate()?;
    Ok(backup)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        t("The file is not a valid Swoopdl settings backup."),
    )
}

fn check_size(len: usize) -> io::Result<()> {
    if len > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            t("The settings backup is too large."),
        ));
    }
    Ok(())
}

fn portable_theme(id: &str) -> bool {
    !id.contains(['/', '\\', ':']) && !matches!(id, "." | "..")
}

pub fn save(path: &Path, settings: &Settings, queues: &[Queue]) -> io::Result<()> {
    let bytes = encode(settings, queues)?;
    craft_atomic::atomic_write_with(path, |writer| writer.write_all(&bytes))
}

pub fn load(path: &Path) -> io::Result<Backup> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}

impl Backup {
    fn validate(&self) -> io::Result<()> {
        if self.format != FORMAT {
            return Err(invalid());
        }
        if self.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                t("This settings backup version is unsupported."),
            ));
        }
        if self.theme.as_deref().is_some_and(|id| !portable_theme(id)) {
            return Err(invalid());
        }
        let mut builtins = HashSet::new();
        if self.settings.builtin_categories.iter().any(|edit| {
            !crate::model::Category::BUILT_IN.contains(&edit.category)
                || !edit.category.editable()
                || !builtins.insert(edit.category)
        }) {
            return Err(invalid());
        }
        let mut names = HashSet::new();
        for queue in &self.queues {
            let schedule = &queue.schedule;
            if queue.name.trim().is_empty()
                || !names.insert(queue.name.to_lowercase())
                || !(1..=99).contains(&queue.files_at_once)
                || [schedule.start_at, schedule.stop_at]
                    .into_iter()
                    .flatten()
                    .any(|(h, m, s)| h >= 24 || m >= 60 || s >= 60)
                || schedule
                    .once
                    .is_some_and(|(y, m, d)| chrono::NaiveDate::from_ymd_opt(y, m, d).is_none())
            {
                return Err(invalid());
            }
        }
        names.clear();
        for category in &self.categories {
            if category.name.trim().is_empty() || !names.insert(category.name.to_lowercase()) {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn restore(self, local: &Settings, queues: &mut Vec<Queue>) -> Settings {
        let mut settings = local.clone();
        self.settings.apply(&mut settings);
        if let Some(theme) = self.theme {
            settings.theme = theme;
        }
        let categories: HashMap<_, _> = settings
            .custom_categories
            .iter()
            .enumerate()
            .map(|(index, category)| (category.name.to_lowercase(), index))
            .collect();
        let ids: HashSet<_> = settings
            .custom_categories
            .iter()
            .map(|category| category.id)
            .collect();
        let mut free_ids = (1..).filter(|id| !ids.contains(id));
        for definition in self.categories {
            if let Some(&index) = categories.get(&definition.name.to_lowercase()) {
                let category = &mut settings.custom_categories[index];
                category.types = definition.types;
                category.folder = definition.folder;
            } else {
                settings.custom_categories.push(CustomCategory {
                    id: free_ids.next().expect("an unused category ID"),
                    name: definition.name,
                    types: definition.types,
                    folder: definition.folder,
                });
            }
        }
        let existing: HashMap<_, _> = queues
            .iter()
            .enumerate()
            .map(|(index, queue)| (queue.name.to_lowercase(), index))
            .collect();
        for definition in self.queues {
            let queue = if let Some(&index) = existing.get(&definition.name.to_lowercase()) {
                if index >= 2 {
                    queues[index].sync = definition.sync;
                }
                &mut queues[index]
            } else {
                queues.push(Queue::new(&definition.name, definition.sync));
                queues.last_mut().unwrap()
            };
            queue.files_at_once = definition.files_at_once;
            queue.speed_limit_kib = definition.speed_limit_kib;
            definition.schedule.apply(&mut queue.schedule);
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_balancing_survives_backup_and_defaults_on_for_older_settings() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(settings.balance_by_speed);
        let mut prefs = Preferences::capture(&settings);
        prefs.balance_by_speed = false;
        let mut json = serde_json::to_value(prefs).unwrap();
        let restored: Preferences = serde_json::from_value(json.clone()).unwrap();
        assert!(!restored.balance_by_speed);
        json.as_object_mut().unwrap().remove("balance_by_speed");
        let legacy: Preferences = serde_json::from_value(json).unwrap();
        assert!(legacy.balance_by_speed);
    }

    #[test]
    fn backup_keeps_credentials_and_download_ids_on_their_original_machine() {
        let source = Settings {
            max_connections: 17,
            proxy_user: "fixture-proxy-user".into(),
            proxy_pass: "fixture-proxy-password".into(),
            site_logins: vec![(
                "example.com".into(),
                "fixture-login".into(),
                "secret".into(),
            )],
            debrid_accounts: vec![crate::settings::DebridAccount {
                secret: "fixture-debrid-key".into(),
                ..Default::default()
            }],
            url_history: vec!["https://example.com/?token=fixture-token".into()],
            ..Default::default()
        };
        let local = Settings {
            proxy_host: "local-proxy".into(),
            proxy_pass: "local-password".into(),
            site_logins: vec![(
                "local.example".into(),
                "local-user".into(),
                "local-key".into(),
            )],
            ..Default::default()
        };
        let mut queues = vec![
            Queue::new("Main download queue", false),
            Queue::new("Synchronization queue", true),
        ];
        queues[0].files_at_once = 7;
        queues[0].speed_limit_kib = Some(128);
        queues[0].schedule.start_at = Some((10, 0, 0));
        queues[0].schedule.open_when_done = Some("fixture-local-program.exe".into());
        queues[0].items = vec![987654];
        queues.push(Queue::new("Photos", false));

        let encoded = encode(&source, &queues).unwrap();
        let json = String::from_utf8(encoded.clone()).unwrap();
        for value in [
            "proxy_pass",
            "site_logins",
            "debrid_accounts",
            "url_history",
            "fixture-",
            "987654",
            "open_when_done",
        ] {
            assert!(!json.contains(value), "backup exposed {value}");
        }
        let backup = decode(&encoded).unwrap();
        let mut destination_queues = vec![
            Queue::new("Main download queue", false),
            Queue::new("Synchronization queue", true),
            Queue::new("Local queue", false),
        ];
        destination_queues[0].items = vec![42, 17];
        destination_queues[0].running = true;
        destination_queues[0].schedule.open_when_done = Some("local-file".into());

        let restored = backup.restore(&local, &mut destination_queues);
        assert_eq!(restored.max_connections, 17);
        assert_eq!(restored.proxy_host, "local-proxy");
        assert_eq!(restored.proxy_pass, "local-password");
        assert_eq!(restored.site_logins, local.site_logins);
        assert_eq!(destination_queues[0].items, [42, 17]);
        assert!(destination_queues[0].running);
        assert_eq!(destination_queues[0].files_at_once, 7);
        assert_eq!(destination_queues[0].speed_limit_kib, Some(128));
        assert_eq!(destination_queues[0].schedule.start_at, Some((10, 0, 0)));
        assert_eq!(
            destination_queues[0].schedule.open_when_done.as_deref(),
            Some("local-file")
        );
        assert_eq!(destination_queues[2].name, "Local queue");
        assert_eq!(destination_queues[3].name, "Photos");
        assert!(destination_queues[3].items.is_empty());
        assert!(!destination_queues[3].running);
    }

    #[test]
    fn malformed_and_credential_bearing_backups_are_rejected() {
        let queues = [
            Queue::new("Main download queue", false),
            Queue::new("Synchronization queue", true),
        ];
        let bytes = encode(&Settings::default(), &queues).unwrap();
        let valid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let reject = |value: serde_json::Value| {
            assert!(decode(&serde_json::to_vec(&value).unwrap()).is_err());
        };
        let mut changed = valid.clone();
        changed["version"] = 2.into();
        reject(changed);
        let mut changed = valid.clone();
        changed["settings"]["proxy_pass"] = "keychain:fixture".into();
        reject(changed);
        let mut changed = valid.clone();
        changed["queues"][0]["items"] = serde_json::json!([42]);
        reject(changed);
        let mut changed = valid.clone();
        changed["queues"][0]["schedule"]["start_at"] = serde_json::json!([24, 0, 0]);
        reject(changed);
        let mut changed = valid.clone();
        changed["theme"] = r"\\machine\share\theme.toml".into();
        reject(changed);
        let mut changed = valid;
        changed["queues"][1]["name"] = "MAIN DOWNLOAD QUEUE".into();
        reject(changed);
        assert!(decode(b"{\"items\": []}").is_err());
    }

    #[test]
    fn restoring_category_definitions_keeps_existing_local_ids() {
        let category = |id, name: &str, types: &str| CustomCategory {
            id,
            name: name.into(),
            types: types.into(),
            folder: None,
        };
        let source = Settings {
            custom_categories: vec![
                category(8, "Audio books", "M4B"),
                category(9, "Photos", "PNG"),
            ],
            ..Default::default()
        };
        let local = Settings {
            custom_categories: vec![
                category(9, "audio books", "MP3"),
                category(8, "Archives", "ZIP"),
            ],
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("swoopdl-settings.json");
        save(&path, &source, &[]).unwrap();
        let restored = load(&path).unwrap().restore(&local, &mut Vec::new());
        assert_eq!(
            restored.custom_categories[0],
            category(9, "audio books", "M4B")
        );
        assert_eq!(restored.custom_categories[1], local.custom_categories[1]);
        assert_eq!(restored.custom_categories[2].name, "Photos");
        assert!(![8, 9].contains(&restored.custom_categories[2].id));
        let again = load(&path).unwrap().restore(&restored, &mut Vec::new());
        assert_eq!(again.custom_categories, restored.custom_categories);
    }
}
