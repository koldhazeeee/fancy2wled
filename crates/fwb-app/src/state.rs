//! The settings in use and as saved, and every way of changing them.
//!
//! A live preview changes what is used without saving it. Unlike the C++ firmware, a save made while a preview is open
//! writes only what that save asks for; the rest of the preview stays a preview.

use fwb_core::auth::{Attempt, Lockout};
use serde_json::{Value, json};

use crate::apply::{self, Applied, Guard, LOCKED, Source};
use crate::json::{as_text, hex_digit};
use crate::relay::Config;
use crate::settings::{self, LayoutType, MAX_LEDS, MAX_TARGETS, Settings, Target};
use crate::store::Store;
use crate::{tables, view};

/// The export file's name for itself.
const EXPORT_FORMAT: &str = "fancy2wled-config";
/// 1: a single target; 2: a list of targets and calibrations.
const EXPORT_VERSION: i64 = 2;

type Tables = [Option<Vec<[u8; 4]>>; MAX_TARGETS];

/// The settings of one board and where they are kept.
pub struct App<S: Store> {
    store: S,
    saved: Settings,
    live: Settings,
    tables: Tables,
    lockout: Lockout,
    generation: u32,
    mqtt_generation: u32,
}

fn lengths(tables: &Tables) -> [usize; MAX_TARGETS] {
    core::array::from_fn(|i| tables.get(i).and_then(Option::as_ref).map_or(0, Vec::len))
}

/// The bytes of a calibration given as hex: 8 characters per LED (zone, zone, blend, distance), or 6 from older
/// versions (no distance).
fn parse_table(start: i64, count: i64, hex: &str) -> Result<Vec<[u8; 4]>, String> {
    let count = usize::try_from(count)
        .ok()
        .filter(|&c| c >= 1 && i32::try_from(c).is_ok_and(|c| c <= MAX_LEDS));
    let Some(count) = count else {
        return Err("LED count out of range".to_owned());
    };
    if !(0..=20_000).contains(&start) {
        return Err("First LED out of range".to_owned());
    }
    let per = match hex.len() {
        n if n == count * 8 => 4,
        n if n == count * 6 => 3,
        _ => return Err("Table size does not match the LED count".to_owned()),
    };
    let digits: Option<Vec<u8>> = hex.bytes().map(hex_digit).collect();
    let digits = digits.ok_or("Table contains invalid characters")?;
    let table: Vec<[u8; 4]> = digits
        .chunks_exact(per * 2)
        .map(|led| {
            let mut entry = [0; 4];
            for (value, pair) in entry.iter_mut().zip(led.as_chunks::<2>().0) {
                *value = pair.iter().fold(0, |v, &d| v * 16 + d);
            }
            entry
        })
        .collect();
    if table
        .iter()
        .any(|&[a, b, ..]| usize::from(a.max(b)) >= fwb_core::frame::ZONES)
    {
        return Err("Table refers to a zone that does not exist".to_owned());
    }
    Ok(table)
}

impl<S: Store> App<S> {
    /// Loads the settings from `store`.
    pub fn new(store: S) -> Self {
        let saved = settings::load(&store);
        let tables = core::array::from_fn(|i| settings::load_table(&store, i));
        Self {
            store,
            live: saved.clone(),
            saved,
            tables,
            lockout: Lockout::default(),
            generation: 0,
            mqtt_generation: 0,
        }
    }

    /// Reads everything again, as after a restart: a preview is gone.
    pub fn reload(&mut self) {
        self.saved = settings::load(&self.store);
        self.live = self.saved.clone();
        self.tables = core::array::from_fn(|i| settings::load_table(&self.store, i));
        self.generation += 1;
    }

    /// The settings in use (with a preview's changes).
    #[must_use]
    pub const fn live(&self) -> &Settings {
        &self.live
    }

    /// The settings as saved.
    #[must_use]
    pub const fn saved(&self) -> &Settings {
        &self.saved
    }

    /// Changes whenever the settings in use change.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Changes when the MQTT settings do.
    #[must_use]
    pub const fn mqtt_generation(&self) -> u32 {
        self.mqtt_generation
    }

    /// The settings in use, for the relay.
    #[must_use]
    pub fn relay_config(&self) -> Config {
        Config {
            generation: self.generation,
            settings: self.live.clone(),
            tables: core::array::from_fn(|i| self.table(i)),
        }
    }

    /// The store.
    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    /// The per-LED table of a target in use.
    #[must_use]
    pub fn table(&self, index: usize) -> Vec<fwb_core::layout::Entry> {
        self.live.targets.get(index).map_or_else(Vec::new, |t| {
            tables::build(t, self.stored(index), tables::geometry(self.live.box_layout))
        })
    }

    fn stored(&self, index: usize) -> Option<&[[u8; 4]]> {
        self.tables.get(index).and_then(Option::as_deref)
    }

    /// The configuration as the setup page reads it.
    #[must_use]
    pub fn config(&self) -> Value {
        view::settings_json(&self.live, |i| self.stored(i))
    }

    fn save(&mut self) -> Result<(), String> {
        settings::save(&mut self.store, &self.saved)
    }

    /// Drops the preview.
    pub fn revert(&mut self) {
        if self.live != self.saved {
            self.live = self.saved.clone();
            self.generation += 1;
        }
    }

    /// Uses a request's settings without saving them.
    ///
    /// # Errors
    ///
    /// Says what is wrong with the request; nothing changes then.
    pub fn preview(&mut self, request: &Value) -> Result<(), String> {
        let mut live = self.live.clone();
        apply::apply(&mut live, request, Source::Preview, &lengths(&self.tables), None)?;
        self.live = live;
        self.generation += 1;
        Ok(())
    }

    /// Saves a request's settings: to the saved settings, and on top of any preview. The update settings are taken only
    /// from the setup page (`Source::Save`), and changing their password needs the current one.
    fn commit(&mut self, request: &Value, source: Source, now_ms: u64) -> Result<(), String> {
        let leds = lengths(&self.tables);
        let mut saved = self.saved.clone();
        let mut guard = Guard {
            lockout: &mut self.lockout,
            now_ms,
        };
        let Applied { mqtt } = apply::apply(&mut saved, request, source, &leds, Some(&mut guard))?;
        let mut live = self.live.clone();
        // the password was checked once above; this copy only takes the same change
        apply::apply(&mut live, request, source, &leds, None)?;
        live.update_on = saved.update_on;
        live.update_auto = saved.update_auto;
        live.update_password.clone_from(&saved.update_password);
        let dropped = saved.targets.len()..self.saved.targets.len();
        self.saved = saved;
        self.live = live;
        for index in dropped {
            // the targets an import leaves out lose their keys and calibrations
            if let Some(table) = self.tables.get_mut(index) {
                *table = None;
            }
            settings::erase_target(&mut self.store, index);
        }
        if mqtt {
            self.mqtt_generation += 1;
        }
        self.generation += 1;
        self.save()
    }

    /// A save from the setup page.
    ///
    /// # Errors
    ///
    /// Says what is wrong with the request (nothing changes then), or that it could not be kept.
    pub fn save_from_page(&mut self, request: &Value, now_ms: u64) -> Result<(), String> {
        self.commit(request, Source::Save, now_ms)
    }

    /// A change from outside the setup page (Home Assistant, the button).
    ///
    /// # Errors
    ///
    /// As [`App::save_from_page`].
    pub fn change(&mut self, request: &Value, now_ms: u64) -> Result<(), String> {
        self.commit(request, Source::Import, now_ms)
    }

    /// Everything worth moving to another board: the settings, calibrations and MQTT settings. Never the Wi-Fi
    /// credentials or the passwords of the setup page and updates; the MQTT password only with `secrets`.
    #[must_use]
    pub fn export(&self, secrets: bool) -> Value {
        let mut config = self.config();
        if let Some(config) = config.as_object_mut() {
            for key in ["wled", "layout", "ota"] {
                config.remove(key);
            }
        }
        if let Some(targets) = config.get_mut("targets").and_then(Value::as_array_mut) {
            for target in targets {
                if let Some(layout) = target.get_mut("layout").and_then(Value::as_object_mut) {
                    layout.remove("hasTable");
                }
                if let Some(target) = target.as_object_mut() {
                    target.remove("usage");
                }
            }
        }
        if let Some(mqtt) = config.get_mut("mqtt").and_then(Value::as_object_mut) {
            mqtt.remove("passSet");
            if secrets && !self.live.mqtt.password.is_empty() {
                mqtt.insert("pass".to_owned(), json!(self.live.mqtt.password));
            }
        }
        let tables: Vec<Value> = self
            .live
            .targets
            .iter()
            .enumerate()
            .filter_map(|(i, target)| {
                let table = self.stored(i)?;
                Some(json!({
                    "target": i, "start": target.start, "count": table.len(),
                    "hex": crate::json::hex(table.as_flattened()),
                }))
            })
            .collect();
        crate::json::object([
            ("format", json!(EXPORT_FORMAT)),
            ("version", json!(EXPORT_VERSION)),
            ("firmware", json!(env!("CARGO_PKG_VERSION"))),
            ("config", config),
            ("tables", Value::Array(tables)),
        ])
    }

    /// Loads an export file: everything or nothing.
    ///
    /// # Errors
    ///
    /// Says why the file was refused.
    pub fn import(&mut self, file: &Value, now_ms: u64) -> Result<(), String> {
        if file.get("format").and_then(Value::as_str) != Some(EXPORT_FORMAT) {
            return Err("This is not a Fancy2WLED config file.".to_owned());
        }
        let version = file.get("version").and_then(Value::as_i64).unwrap_or(0);
        if version < 1 {
            return Err("This config file has no version number.".to_owned());
        }
        if version > EXPORT_VERSION {
            return Err(
                "This config file was made by a newer version of Fancy2WLED. Update this board first.".to_owned(),
            );
        }
        let Some(config) = file.get("config").filter(|c| c.is_object()) else {
            return Err("The config file has no settings in it.".to_owned());
        };
        let before = (self.saved.clone(), self.live.clone(), self.tables.clone());
        let outcome = self.load_file(file, version, config, now_ms);
        if outcome.is_err() {
            (self.saved, self.live, self.tables) = before;
            // put the stored calibrations back as they were
            for i in 0..MAX_TARGETS {
                let table = self.tables.get(i).and_then(Option::as_deref);
                settings::save_table(&mut self.store, i, table)?;
            }
            self.save()?;
        }
        outcome
    }

    fn load_file(&mut self, file: &Value, version: i64, config: &Value, now_ms: u64) -> Result<(), String> {
        let empty = Value::Null;
        let entries: Vec<&Value> = match file.get("tables").and_then(Value::as_array) {
            Some(list) if version >= 2 => list.iter().collect(),
            _ if version == 1 => file.get("table").filter(|t| !t.is_null()).into_iter().collect(),
            _ => Vec::new(),
        };
        // the calibrations go in first, so a "table" layout is valid when the settings arrive
        for entry in entries {
            let entry = if entry.is_object() { entry } else { &empty };
            let target = entry.get("target").and_then(Value::as_i64).unwrap_or(0);
            let number = |key: &str, missing: i64| entry.get(key).and_then(Value::as_i64).unwrap_or(missing);
            let hex = entry.get("hex").map_or_else(String::new, as_text);
            self.store_table(target, number("start", -1), number("count", 0), &hex)
                .map_err(|e| format!("The calibration in the file is not valid: {e}"))?;
        }
        self.commit(config, Source::Import, now_ms)
    }

    /// Keeps a calibration and switches its target to it.
    fn store_table(&mut self, target: i64, start: i64, count: i64, hex: &str) -> Result<(), String> {
        let index = usize::try_from(target)
            .ok()
            .filter(|&i| i < MAX_TARGETS)
            .ok_or("No such target")?;
        let table = parse_table(start, count, hex)?;
        for s in [&mut self.saved, &mut self.live] {
            if let Some(target) = s.targets.get_mut(index) {
                target.start = i32::try_from(start).unwrap_or(0);
                target.count = i32::try_from(table.len()).unwrap_or(0);
                target.layout = LayoutType::Table;
            }
        }
        settings::save_table(&mut self.store, index, Some(&table))?;
        if let Some(slot) = self.tables.get_mut(index) {
            *slot = Some(table);
        }
        Ok(())
    }

    /// The targets in use become the saved ones again (a change to the list ends a preview of it).
    fn show_saved_targets(&mut self) -> Result<(), String> {
        self.live.targets.clone_from(&self.saved.targets);
        self.generation += 1;
        self.save()
    }

    /// Adds an empty target at the end.
    ///
    /// # Errors
    ///
    /// When there are four already.
    pub fn add_target(&mut self) -> Result<(), String> {
        let index = self.saved.targets.len();
        if index >= MAX_TARGETS {
            return Err(format!("There can be at most {MAX_TARGETS} targets"));
        }
        self.saved.targets.push(Target::numbered(index));
        if let Some(table) = self.tables.get_mut(index) {
            *table = None;
        }
        settings::save_table(&mut self.store, index, None)?;
        self.show_saved_targets()
    }

    /// Removes a target; the later ones move up.
    ///
    /// # Errors
    ///
    /// When it is the only one or does not exist.
    pub fn remove_target(&mut self, index: i64) -> Result<(), String> {
        let count = self.saved.targets.len();
        if count <= 1 {
            return Err("At least one target is needed".to_owned());
        }
        let Some(i) = usize::try_from(index).ok().filter(|&i| i < count) else {
            return Err(format!("There is no target {}", index.saturating_add(1)));
        };
        self.saved.targets.remove(i);
        if let Some(later) = self.tables.get_mut(i..) {
            later.rotate_left(1);
        }
        if let Some(last) = self.tables.get_mut(MAX_TARGETS - 1) {
            *last = None;
        }
        for j in i..count - 1 {
            let table = self.tables.get(j).and_then(Option::as_deref);
            settings::save_table(&mut self.store, j, table)?;
        }
        settings::erase_target(&mut self.store, count - 1);
        self.show_saved_targets()
    }

    /// Sets (8 to 64 characters) or removes ("") the setup page's password; when one is set, `current` must be it.
    ///
    /// # Errors
    ///
    /// Says why not.
    pub fn set_page_password(&mut self, current: &str, password: &str, now_ms: u64) -> Result<(), String> {
        if !self.saved.page_password.is_empty() {
            match self.lockout.attempt(current, &self.saved.page_password, now_ms) {
                Attempt::Right => {}
                Attempt::Locked => return Err(LOCKED.to_owned()),
                Attempt::Wrong => return Err("The current page password is wrong.".to_owned()),
            }
        }
        if !password.is_empty() && !fwb_core::auth::valid_password(password) {
            return Err(
                "The page password must be 8 to 64 characters (letters, digits, symbols or spaces).".to_owned(),
            );
        }
        password.clone_into(&mut self.saved.page_password);
        password.clone_into(&mut self.live.page_password);
        self.save()
    }

    /// Whether a change may be made with this password; `Err` carries the message to show.
    ///
    /// # Errors
    ///
    /// When the page has a password and this is not it.
    pub fn authorise(&mut self, given: &str, now_ms: u64) -> Result<(), &'static str> {
        if self.live.page_password.is_empty() {
            return Ok(());
        }
        match self.lockout.attempt(given, &self.live.page_password, now_ms) {
            Attempt::Right => Ok(()),
            Attempt::Locked => Err(LOCKED),
            Attempt::Wrong => Err("This setup page has a password. Type it to make changes."),
        }
    }

    /// The password check of a firmware upload (shared lockout with the setup page's).
    pub fn check_update_password(&mut self, given: &str, now_ms: u64) -> Attempt {
        self.lockout.attempt(given, &self.live.update_password, now_ms)
    }

    /// Saves the Wi-Fi network to join, from the setup access point.
    ///
    /// # Errors
    ///
    /// When the name or password cannot be a network's, or it could not be kept.
    pub fn set_wifi(&mut self, ssid: &str, password: &str) -> Result<(), String> {
        if ssid.is_empty() || ssid.len() > 32 || password.len() > 63 {
            return Err("Enter the network name (and a password of at most 63 characters).".to_owned());
        }
        for s in [&mut self.saved, &mut self.live] {
            ssid.clone_into(&mut s.ssid);
            password.clone_into(&mut s.wifi_password);
        }
        self.save()
    }

    /// The picture map of a target with an unsaved edit: how many of its LEDs follow each zone, and its LED count.
    ///
    /// # Errors
    ///
    /// When the target does not exist or the edit is not valid.
    pub fn usage(&self, index: i64, edit: &Value) -> Result<([f32; 24], i32), String> {
        let found = usize::try_from(index)
            .ok()
            .and_then(|i| self.live.targets.get(i).map(|t| (i, t.clone())));
        let Some((i, mut target)) = found else {
            return Err(format!("There is no target {}", index.saturating_add(1)));
        };
        if !edit.is_null() {
            apply::apply_target(&mut target, self.stored(i).map_or(0, <[_]>::len), edit)?;
        }
        let shown = if (0..=MAX_LEDS).contains(&target.count) {
            view::usage_of(&target, self.stored(i), tables::geometry(self.live.box_layout))
        } else {
            [0.0; 24]
        };
        Ok((shown, target.count))
    }

    /// Erases everything, Wi-Fi included.
    pub fn factory_reset(&mut self) {
        self.store.clear();
        self.reload();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::MemoryStore;

    fn app() -> App<MemoryStore> {
        App::new(MemoryStore::default())
    }

    #[test]
    fn a_save_during_a_preview_saves_only_what_was_asked() {
        let mut app = app();
        app.preview(&json!({ "look": { "vibrance": 33 } })).unwrap();
        app.save_from_page(&json!({ "relay": { "enabled": false } }), 0)
            .unwrap();
        assert_eq!((app.live().look.vibrance, app.saved().look.vibrance), (33, 0));
        assert!(!app.saved().enabled && !app.live().enabled);
        app.revert();
        assert_eq!((app.live().look.vibrance, app.live().enabled), (0, false));
        assert_eq!(settings::load(app.store()).look.vibrance, 0);
    }

    #[test]
    fn saving_the_previewed_values_ends_the_preview() {
        let mut app = app();
        app.preview(&json!({ "look": { "vibrance": 20 } })).unwrap();
        app.save_from_page(&json!({ "look": { "vibrance": 20 } }), 0).unwrap();
        assert_eq!(app.live(), app.saved());
    }

    #[test]
    fn a_refused_request_changes_nothing() {
        let mut app = app();
        let before = app.config();
        assert!(
            app.save_from_page(&json!({ "look": { "vibrance": 5 }, "wled": { "count": 5000 } }), 0)
                .is_err()
        );
        assert!(
            app.import(
                &json!({ "format": "fancy2wled-config", "version": 2, "config": { "wled": { "count": -5 } },
                                    "tables": [ { "target": 0, "start": 0, "count": 1, "hex": "00000000" } ] }),
                0
            )
            .is_err()
        );
        assert_eq!(app.config(), before);
        assert!(
            settings::load_table(app.store(), 0).is_none(),
            "the refused file left a calibration behind"
        );
    }

    #[test]
    fn calibrations_move_with_their_targets() {
        let mut app = app();
        app.add_target().unwrap();
        let file = json!({ "format": "fancy2wled-config", "version": 2,
            "config": { "targets": [ {}, { "layout": { "type": "table" }, "wled": { "count": 2 } } ] },
            "tables": [ { "target": 1, "start": 0, "count": 2, "hex": "0100000002000000" } ] });
        app.import(&file, 0).unwrap();
        app.remove_target(0).unwrap();
        assert_eq!(app.table(0).len(), 2);
        assert!(settings::load_table(app.store(), 0).is_some() && settings::load_table(app.store(), 1).is_none());
    }

    #[test]
    fn the_page_password_locks_after_five_wrong_tries() {
        let mut app = app();
        app.set_page_password("", "password-1", 0).unwrap();
        for _ in 0..4 {
            assert!(app.authorise("nope", 0).is_err());
        }
        assert_eq!(app.authorise("nope", 0), Err(LOCKED));
        assert_eq!(app.authorise("password-1", 1000), Err(LOCKED));
        assert_eq!(app.authorise("password-1", 61_000), Ok(()));
    }
}
