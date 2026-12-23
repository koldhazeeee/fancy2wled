//! The settings, and reading and writing them as the C++ firmware did (`src/settings.cpp`): the same keys and types,
//! defaults and limits, so a board keeps everything across an update and can be taken back.

use fwb_core::keys::{self, Kind, MAX_KEY};

use crate::store::{Store, Stored};

/// Targets a board can have.
pub const MAX_TARGETS: usize = keys::MAX_TARGETS;
/// LEDs one target can have.
pub const MAX_LEDS: i32 = 1000;
/// LEDs over all targets together.
pub const MAX_TOTAL_LEDS: i32 = 2000;
/// Segments a Govee light can have.
pub const MAX_SEGMENTS: i32 = 60;
/// The longest a stored calibration can be, in bytes (four per LED).
const MAX_TABLE: usize = 4 * 1000;

/// What a target is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TargetKind {
    /// A WLED.
    #[default]
    Wled,
    /// A Govee light on its LAN API.
    Govee,
}

/// How a target's LEDs are placed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutType {
    /// A straight run along one side.
    #[default]
    Linear,
    /// Around the four sides.
    Loop,
    /// A stored calibration.
    Table,
    /// One colour for the whole light.
    Single,
}

impl LayoutType {
    /// The stored number.
    #[must_use]
    pub const fn index(self) -> i32 {
        match self {
            Self::Linear => 0,
            Self::Loop => 1,
            Self::Table => 2,
            Self::Single => 3,
        }
    }

    const fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Loop,
            2 => Self::Table,
            3 => Self::Single,
            _ => Self::Linear,
        }
    }
}

/// What happens when the TV is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TvMode {
    /// Keep streaming.
    Nothing,
    /// Hand the lights back.
    #[default]
    HandBack,
    /// Switch them off.
    Off,
}

impl TvMode {
    const fn index(self) -> i32 {
        match self {
            Self::Nothing => 0,
            Self::HandBack => 1,
            Self::Off => 2,
        }
    }

    const fn from_index(index: i32) -> Self {
        match index {
            0 => Self::Nothing,
            2 => Self::Off,
            _ => Self::HandBack,
        }
    }
}

/// One place the picture is streamed to.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the settings as stored: each is an independent switch"
)]
pub struct Target {
    /// Shown on the setup page.
    pub name: String,
    /// WLED or Govee.
    pub kind: TargetKind,
    /// False: nothing is streamed to it.
    pub enabled: bool,
    /// The WLED's (or light's) address.
    pub host: String,
    /// First LED on the WLED.
    pub start: i32,
    /// LEDs (Govee: segments).
    pub count: i32,
    /// Switch the WLED on when the stream starts.
    pub turn_on: bool,
    /// Put it back when the stream stops.
    pub restore: bool,
    /// RGBW: the common part of the colours goes to white.
    pub white_min: bool,
    /// The WLED's brightness while streaming (-1: leave it).
    pub brightness: i32,
    /// This target's brightness relative to the others.
    pub trim: f32,
    /// How sharp the zone edges are.
    pub sharp: i32,
    /// This target's saturation.
    pub saturation: f32,
    /// Blend along the colour wheel.
    pub vivid: bool,
    /// Switch off the LEDs outside the TV part.
    pub dark_outside: bool,
    /// Blur along the strip, in LEDs.
    pub blur: i32,
    /// The layout.
    pub layout: LayoutType,
    /// LED 0 at the right end (top and bottom runs) or the bottom (side runs).
    pub led0_right: bool,
    /// The side of a straight run: 0 top, 1 right, 2 bottom, 3 left.
    pub edge: i32,
    /// First LED level with the TV (-1: the whole run).
    pub span_first: i32,
    /// Last LED level with the TV.
    pub span_last: i32,
    /// Where a loop starts.
    pub corner: i32,
    /// A loop running counter-clockwise.
    pub counter_clockwise: bool,
    /// Loop LEDs per side (all 0: automatic).
    pub sides: [i32; 4],
    /// Moves a loop's start.
    pub shift: i32,
    /// Mix and blur in linear light.
    pub linear_light: bool,
    /// White balance gains.
    pub white: [f32; 3],
    /// Single-colour mode: 0 to 3.
    pub single: i32,
    /// Its zones: 0 to 4.
    pub single_zones: i32,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: TargetKind::Wled,
            enabled: true,
            host: String::new(),
            start: 0,
            count: 0,
            turn_on: true,
            restore: true,
            white_min: false,
            brightness: -1,
            trim: 1.0,
            sharp: 0,
            saturation: 1.0,
            vivid: false,
            dark_outside: false,
            blur: 0,
            layout: LayoutType::Linear,
            led0_right: false,
            edge: 0,
            span_first: -1,
            span_last: -1,
            corner: 0,
            counter_clockwise: false,
            sides: [0; 4],
            shift: 0,
            linear_light: false,
            white: [1.0; 3],
            single: 0,
            single_zones: 0,
        }
    }
}

impl Target {
    /// A new target number `index` (0-based), with its default name.
    #[must_use]
    pub fn numbered(index: usize) -> Self {
        Self {
            name: format!("Target {}", index + 1),
            ..Self::default()
        }
    }
}

/// The shared look.
#[derive(Clone, Debug, PartialEq)]
#[expect(missing_docs, reason = "the setup page's Look settings, by their names there")]
pub struct Look {
    pub brightness: f32,
    pub gamma: f32,
    pub saturation: f32,
    pub smoothing: f32,
    pub boost: f32,
    pub temperature: i32,
    pub vibrance: i32,
    pub levels: i32,
    pub box_speed: i32,
    pub flash_limit: i32,
    pub fade_ms: i32,
    pub predict: bool,
    pub snap_cuts: bool,
    pub adaptive: i32,
    pub motion: i32,
    pub deadband: f32,
    pub black_cut: i32,
    pub dither: bool,
    pub smooth_out: i32,
    pub fps: i32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            brightness: 1.0,
            gamma: 1.0,
            saturation: 1.0,
            smoothing: 0.5,
            boost: 0.0,
            temperature: 0,
            vibrance: 0,
            levels: 0,
            box_speed: 40,
            flash_limit: 0,
            fade_ms: 0,
            predict: false,
            snap_cuts: false,
            adaptive: 0,
            motion: 0,
            deadband: 0.0,
            black_cut: 0,
            dither: false,
            smooth_out: 100,
            fps: 30,
        }
    }
}

/// Home Assistant over MQTT.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "the setup page's MQTT settings, by their names there")]
pub struct Mqtt {
    pub on: bool,
    pub host: String,
    pub port: i32,
    pub user: String,
    pub password: String,
    pub base: String,
    pub discovery: String,
    pub ambient: i32,
    pub performance: bool,
}

/// Everything that is stored.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, each a setting of its own"
)]
pub struct Settings {
    /// One to four targets.
    pub targets: Vec<Target>,
    /// False: paused.
    pub enabled: bool,
    /// What to do when the TV is off.
    pub tv_mode: TvMode,
    /// Seconds of black before it counts as off.
    pub tv_seconds: i32,
    /// The shared look.
    pub look: Look,
    /// Home Assistant.
    pub mqtt: Mqtt,
    /// Firmware updates over Wi-Fi are on.
    pub update_on: bool,
    /// Their password.
    pub update_password: String,
    /// Look for a new release on the internet now and then. Off unless asked for.
    pub update_auto: bool,
    /// The setup page's password.
    pub page_password: String,
    /// Only accept the box from this address.
    pub box_host: String,
    /// The box sends its picture mirrored.
    pub box_mirror: bool,
    /// 0: the first box's zones, 1: the newer box's.
    pub box_layout: i32,
    /// Wi-Fi network.
    pub ssid: String,
    /// Wi-Fi password.
    pub wifi_password: String,
}

/// Typed reads of a store with the C++ firmware's defaults.
struct Read<'a> {
    store: &'a dyn Store,
}

impl Read<'_> {
    fn int(&self, key: &str, default: i32) -> i32 {
        match self.store.read(key, Kind::I32) {
            Some(Stored::I32(v)) => v,
            _ => default,
        }
    }

    fn switch(&self, key: &str, default: bool) -> bool {
        match self.store.read(key, Kind::Bool) {
            Some(Stored::Bool(v)) => v,
            _ => default,
        }
    }

    fn float(&self, key: &str, default: f32) -> f32 {
        match self.store.read(key, Kind::F32) {
            Some(Stored::F32(v)) => v,
            _ => default,
        }
    }

    fn text(&self, key: &str, default: &str) -> String {
        match self.store.read(key, Kind::Text) {
            Some(Stored::Text(v)) => v,
            _ => default.to_owned(),
        }
    }
}

/// `value` when it is inside `range`, else `default`: how the C++ treated out-of-range stored numbers.
fn within(value: i32, range: std::ops::RangeInclusive<i32>, default: i32) -> i32 {
    if range.contains(&value) { value } else { default }
}

/// The key of a target's setting.
fn key_of(base: &str, target: usize) -> String {
    let mut buffer = [0; MAX_KEY];
    keys::target_key(base, target, &mut buffer).unwrap_or(base).to_owned()
}

fn load_target(store: &dyn Store, index: usize) -> Target {
    let read = Read { store };
    let k = |base: &str| key_of(base, index);
    let kind = if read.int(&k("tKind"), 0) == 1 {
        TargetKind::Govee
    } else {
        TargetKind::Wled
    };
    let govee = kind == TargetKind::Govee;
    let gain = |base: &str| {
        let v = read.float(&k(base), 1.0);
        if (0.5..=1.5).contains(&v) { v } else { 1.0 }
    };
    let saturation = read.float(&k("tSat"), 1.0);
    Target {
        name: read.text(&k("tName"), &format!("Target {}", index + 1)),
        kind,
        sharp: read.int(&k("lSharp"), if govee { 100 } else { 0 }).clamp(0, 100),
        vivid: read.switch(&k("lVivid"), govee),
        dark_outside: read.switch(&k("tDark"), false),
        blur: read.int(&k("tBlur"), 0).clamp(0, 20),
        saturation: saturation.clamp(0.0, 3.0),
        enabled: read.switch(&k("tOn"), true),
        trim: read.float(&k("tTrim"), 1.0),
        host: read.text(&k("wHost"), ""),
        start: read.int(&k("wStart"), 0),
        count: read.int(&k("wCount"), 0),
        turn_on: read.switch(&k("wOn"), true),
        restore: read.switch(&k("wRestore"), true),
        brightness: read.int(&k("wBri"), -1),
        white_min: read.switch(&k("whiteMin"), false),
        layout: LayoutType::from_index(read.int(&k("lType"), 0)),
        led0_right: read.switch(&k("lRight"), false),
        edge: within(read.int(&k("lEdge"), 0), 0..=3, 0),
        span_first: read.int(&k("lSf"), -1),
        span_last: read.int(&k("lSl"), -1),
        corner: read.int(&k("lCorner"), 0),
        counter_clockwise: read.switch(&k("lCcw"), false),
        sides: core::array::from_fn(|side| read.int(&k(&format!("lS{side}")), 0)),
        shift: read.int(&k("lShift"), 0),
        linear_light: read.switch(&k("tLin"), false),
        white: [gain("tWr"), gain("tWg"), gain("tWb")],
        single: within(read.int(&k("lSgl"), 0), 0..=3, 0),
        single_zones: within(read.int(&k("lSgz"), 0), 0..=4, 0),
    }
}

/// A target's stored calibration: four bytes per LED (zone, zone, blend, distance).
#[must_use]
pub fn load_table(store: &dyn Store, index: usize) -> Option<Vec<[u8; 4]>> {
    let Some(Stored::Blob(bytes)) = store.read(&key_of("tbl4", index), Kind::Blob) else {
        return None;
    };
    if bytes.is_empty() || bytes.len() > MAX_TABLE {
        return None;
    }
    let (entries, rest) = bytes.as_chunks::<4>();
    rest.is_empty().then(|| entries.to_vec())
}

/// Writes or removes a target's calibration.
///
/// # Errors
///
/// Says why the store could not keep it.
pub fn save_table(store: &mut dyn Store, index: usize, table: Option<&[[u8; 4]]>) -> Result<(), String> {
    let key = key_of("tbl4", index);
    if let Some(table) = table.filter(|t| !t.is_empty()) {
        store.write(&key, Stored::Blob(table.as_flattened().to_vec()))
    } else {
        store.remove(&key);
        Ok(())
    }
}

/// Removes every key of a target that no longer exists.
pub fn erase_target(store: &mut dyn Store, index: usize) {
    for (base, _) in keys::TARGET {
        store.remove(&key_of(base, index));
    }
}

/// Reads the settings, with the C++ firmware's defaults and limits.
#[must_use]
pub fn load(store: &dyn Store) -> Settings {
    let read = Read { store };
    let count = usize::try_from(read.int("nT", 1).clamp(1, 4)).unwrap_or(1);
    let targets = (0..count)
        .map(|i| {
            let mut target = load_target(store, i);
            if target.layout == LayoutType::Table && load_table(store, i).is_none() {
                target.layout = LayoutType::Linear;
            }
            target
        })
        .collect();
    let deadband = read.float("kDead", 0.0);
    let update_password = read.text("otaPass", "");
    Settings {
        targets,
        enabled: read.switch("enabled", true),
        tv_mode: TvMode::from_index(read.int("tvMode", 1)),
        tv_seconds: within(read.int("tvSecs", 15), 3..=600, 15),
        look: Look {
            brightness: read.float("kBri", 1.0),
            gamma: read.float("kGam", 1.0),
            saturation: read.float("kSat", 1.0),
            smoothing: read.float("kSmo", 0.5),
            boost: read.float("kBoost", 0.0),
            temperature: within(read.int("kTmp", 0), -100..=50, 0),
            vibrance: within(read.int("kVib", 0), -100..=100, 0),
            levels: within(read.int("kLvl", 0), 0..=2, 0),
            box_speed: read.int("kBsp", 40).clamp(10, 100),
            deadband: if deadband >= 0.0 { deadband.min(8.0) } else { 0.0 },
            black_cut: read.int("kBcut", 0).clamp(0, 10),
            dither: read.switch("kDith", false),
            adaptive: within(read.int("kAdp", 0), 0..=100, 0),
            snap_cuts: read.switch("kSnap", false),
            predict: read.switch("kPred", false),
            fade_ms: within(read.int("kFade", 0), 0..=2000, 0),
            flash_limit: within(read.int("kFlash", 0), 0..=100, 0),
            motion: read.int("kMot", 0).clamp(0, 100),
            smooth_out: read.int("kOut", 100),
            fps: within(read.int("fps", 30), 20..=60, 30),
        },
        mqtt: Mqtt {
            on: read.switch("mqOn", false),
            host: read.text("mqHost", ""),
            port: read.int("mqPort", 1883),
            user: read.text("mqUser", ""),
            password: read.text("mqPass", ""),
            base: read.text("mqBase", ""),
            discovery: read.text("mqDisc", "homeassistant"),
            performance: read.switch("perf", false),
            ambient: within(read.int("mqAmb", 0), 0..=4, 0),
        },
        // never on without a password
        update_on: read.switch("otaOn", false) && !update_password.is_empty(),
        update_password,
        update_auto: read.switch("updAuto", false),
        page_password: read.text("pgPass", ""),
        box_host: read.text("boxHost", ""),
        box_mirror: read.switch("boxMir", false),
        box_layout: i32::from(read.int("boxLay", 0) == 1),
        ssid: read.text("ssid", ""),
        wifi_password: read.text("pass", ""),
    }
}

fn target_values(t: &Target) -> Vec<(&'static str, Stored)> {
    use Stored::{Bool, F32, I32, Text};
    let [s0, s1, s2, s3] = t.sides;
    let [red, green, blue] = t.white;
    vec![
        ("tName", Text(t.name.clone())),
        ("tKind", I32(i32::from(t.kind == TargetKind::Govee))),
        ("lSharp", I32(t.sharp)),
        ("tSat", F32(t.saturation)),
        ("lVivid", Bool(t.vivid)),
        ("tDark", Bool(t.dark_outside)),
        ("tBlur", I32(t.blur)),
        ("tOn", Bool(t.enabled)),
        ("tTrim", F32(t.trim)),
        ("wHost", Text(t.host.clone())),
        ("wStart", I32(t.start)),
        ("wCount", I32(t.count)),
        ("wOn", Bool(t.turn_on)),
        ("wRestore", Bool(t.restore)),
        ("wBri", I32(t.brightness)),
        ("whiteMin", Bool(t.white_min)),
        ("lType", I32(t.layout.index())),
        ("lRight", Bool(t.led0_right)),
        ("lEdge", I32(t.edge)),
        ("lSf", I32(t.span_first)),
        ("lSl", I32(t.span_last)),
        ("lCorner", I32(t.corner)),
        ("lCcw", Bool(t.counter_clockwise)),
        ("lS0", I32(s0)),
        ("lS1", I32(s1)),
        ("lS2", I32(s2)),
        ("lS3", I32(s3)),
        ("lShift", I32(t.shift)),
        ("tLin", Bool(t.linear_light)),
        ("tWr", F32(red)),
        ("tWg", F32(green)),
        ("tWb", F32(blue)),
        ("lSgl", I32(t.single)),
        ("lSgz", I32(t.single_zones)),
    ]
}

/// Writes the settings, as the C++ firmware did (calibrations are written when they change).
///
/// # Errors
///
/// Says why the store could not keep a value; the others are still written.
pub fn save(store: &mut dyn Store, s: &Settings) -> Result<(), String> {
    use Stored::{Bool, F32, I32, Text};
    let l = &s.look;
    let m = &s.mqtt;
    let mut values: Vec<(String, Stored)> = vec![("nT".to_owned(), I32(i32::try_from(s.targets.len()).unwrap_or(1)))];
    for (i, target) in s.targets.iter().enumerate() {
        values.extend(target_values(target).into_iter().map(|(base, v)| (key_of(base, i), v)));
    }
    let global = [
        ("kBri", F32(l.brightness)),
        ("kGam", F32(l.gamma)),
        ("kSat", F32(l.saturation)),
        ("kSmo", F32(l.smoothing)),
        ("kBoost", F32(l.boost)),
        ("kMot", I32(l.motion)),
        ("kAdp", I32(l.adaptive)),
        ("kSnap", Bool(l.snap_cuts)),
        ("kPred", Bool(l.predict)),
        ("kFade", I32(l.fade_ms)),
        ("kFlash", I32(l.flash_limit)),
        ("kDead", F32(l.deadband)),
        ("kBcut", I32(l.black_cut)),
        ("kDith", Bool(l.dither)),
        ("kBsp", I32(l.box_speed)),
        ("kLvl", I32(l.levels)),
        ("kTmp", I32(l.temperature)),
        ("kVib", I32(l.vibrance)),
        ("enabled", Bool(s.enabled)),
        ("tvMode", I32(s.tv_mode.index())),
        ("tvSecs", I32(s.tv_seconds)),
        ("mqOn", Bool(m.on)),
        ("mqHost", Text(m.host.clone())),
        ("mqPort", I32(m.port)),
        ("mqUser", Text(m.user.clone())),
        ("mqPass", Text(m.password.clone())),
        ("mqBase", Text(m.base.clone())),
        ("mqDisc", Text(m.discovery.clone())),
        ("perf", Bool(m.performance)),
        ("mqAmb", I32(m.ambient)),
        ("otaOn", Bool(s.update_on)),
        ("otaPass", Text(s.update_password.clone())),
        ("updAuto", Bool(s.update_auto)),
        ("pgPass", Text(s.page_password.clone())),
        ("kOut", I32(l.smooth_out)),
        ("fps", I32(l.fps)),
        ("boxHost", Text(s.box_host.clone())),
        ("boxMir", Bool(s.box_mirror)),
        ("boxLay", I32(s.box_layout)),
        ("ssid", Text(s.ssid.clone())),
        ("pass", Text(s.wifi_password.clone())),
    ];
    values.extend(global.into_iter().map(|(k, v)| (k.to_owned(), v)));
    let mut failed = None;
    for (key, value) in values {
        if let Err(error) = store.write(&key, value) {
            failed.get_or_insert(format!("{key}: {error}"));
        }
    }
    failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::store::MemoryStore;

    /// Every key of the compatibility contract is written, with its type.
    #[test]
    fn a_save_writes_every_key_and_nothing_else() {
        let mut store = MemoryStore::default();
        let mut settings = load(&store);
        settings.targets = (0..4).map(Target::numbered).collect();
        save(&mut store, &settings).unwrap();
        let mut expected = BTreeSet::new();
        for &(key, kind) in keys::GLOBAL {
            assert!(store.read(key, kind).is_some(), "{key} is missing or of another type");
            expected.insert(key.to_owned());
        }
        for target in 0..4 {
            for &(base, kind) in keys::TARGET.iter().filter(|(base, _)| *base != "tbl4") {
                let key = key_of(base, target);
                assert!(store.read(&key, kind).is_some(), "{key} is missing or of another type");
                expected.insert(key);
            }
        }
        let written: BTreeSet<String> = store.to_json().as_object().unwrap().keys().cloned().collect();
        assert_eq!(written, expected);
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let mut store = MemoryStore::default();
        let mut settings = load(&store);
        settings.targets[0].host = "wled.local".to_owned();
        settings.targets[0].white = [1.2, 1.0, 0.8];
        settings.targets[0].sides = [1, 2, 3, 4];
        settings.look.boost = 0.6;
        settings.tv_mode = TvMode::Off;
        save(&mut store, &settings).unwrap();
        assert_eq!(load(&store), settings);
    }

    #[test]
    fn stored_values_outside_their_limits_fall_back() {
        let mut store = MemoryStore::default();
        store.write("fps", Stored::I32(500)).unwrap();
        store.write("tvSecs", Stored::I32(1)).unwrap();
        store.write("kBsp", Stored::I32(1)).unwrap();
        store.write("lType", Stored::I32(2)).unwrap();
        let s = load(&store);
        assert_eq!((s.look.fps, s.tv_seconds, s.look.box_speed), (30, 15, 10));
        assert_eq!(
            s.targets[0].layout,
            LayoutType::Linear,
            "a table layout without a table"
        );
    }
}
