//! The settings the C++ firmware stored. Read only: nothing is ever written or erased here.

use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDataType, NvsDefault};
use esp_idf_svc::sys::EspError;
use fwb_core::keys::{self, Kind};

type Store = EspNvs<NvsDefault>;

pub(crate) struct Target {
    pub(crate) name: String,
    pub(crate) govee: bool,
    pub(crate) leds: i32,
}

/// How well the stored settings match the types the Rust firmware expects.
#[derive(Default)]
pub(crate) struct Report {
    pub(crate) present: usize,
    pub(crate) absent: Vec<String>,
    pub(crate) wrong_type: Vec<String>,
}

pub(crate) struct Settings {
    pub(crate) ssid: String,
    pub(crate) password: String,
    pub(crate) update_enabled: bool,
    pub(crate) update_password: String,
    pub(crate) targets: Vec<Target>,
    pub(crate) report: Report,
}

fn text(store: &Store, key: &str) -> Result<Option<String>, EspError> {
    let Some(length) = store.str_len(key)? else {
        return Ok(None);
    };
    let mut buffer = vec![0; length];
    Ok(store.get_str(key, &mut buffer)?.map(str::to_owned))
}

/// Whether the value under `key` reads as `kind`.
fn reads_as(store: &Store, key: &str, kind: Kind) -> bool {
    match kind {
        Kind::I32 => store.get_i32(key).is_ok_and(|v| v.is_some()),
        Kind::Bool => store.get_u8(key).is_ok_and(|v| v.is_some_and(|v| v <= 1)),
        Kind::Text => text(store, key).is_ok_and(|v| v.is_some()),
        Kind::F32 => store.blob_len(key).is_ok_and(|v| v == Some(4)),
        Kind::Blob => store.blob_len(key).is_ok_and(|v| v.is_some()),
    }
}

/// The flash type a kind of value is stored as.
const fn stored_as(kind: Kind) -> NvsDataType {
    match kind {
        Kind::I32 => NvsDataType::I32,
        Kind::Bool => NvsDataType::U8,
        Kind::Text => NvsDataType::Str,
        Kind::F32 | Kind::Blob => NvsDataType::Blob,
    }
}

fn check(store: &Store, key: &str, kind: Kind, report: &mut Report) -> Result<(), EspError> {
    match store.find_key(key)? {
        None => report.absent.push(key.to_owned()),
        Some(found) if matches_type(found, stored_as(kind)) && reads_as(store, key, kind) => report.present += 1,
        Some(_) => report.wrong_type.push(key.to_owned()),
    }
    Ok(())
}

fn matches_type(found: NvsDataType, wanted: NvsDataType) -> bool {
    found as u32 == wanted as u32
}

pub(crate) fn load(partition: EspDefaultNvsPartition) -> Result<Settings, EspError> {
    let store = EspNvs::new(partition, keys::NAMESPACE, false)?;
    let count = store.get_i32("nT")?.unwrap_or(1).clamp(1, 4);
    let count = usize::try_from(count).unwrap_or(1);
    let mut report = Report::default();
    for &(key, kind) in keys::GLOBAL {
        check(&store, key, kind, &mut report)?;
    }
    let mut targets = Vec::new();
    let mut buffer = [0; keys::MAX_KEY];
    for target in 0..count {
        for &(base, kind) in keys::TARGET {
            if let Some(key) = keys::target_key(base, target, &mut buffer) {
                check(&store, key, kind, &mut report)?;
            }
        }
        let mut name = String::new();
        if let Some(key) = keys::target_key("tName", target, &mut buffer) {
            name = text(&store, key)?.unwrap_or_default();
        }
        let mut number = |base: &str| -> Result<i32, EspError> {
            keys::target_key(base, target, &mut buffer).map_or(Ok(0), |key| Ok(store.get_i32(key)?.unwrap_or(0)))
        };
        let govee = number("tKind")? == 1;
        let leds = number("wCount")?;
        targets.push(Target { name, govee, leds });
    }
    let update_password = text(&store, "otaPass")?.unwrap_or_default();
    Ok(Settings {
        ssid: text(&store, "ssid")?.unwrap_or_default(),
        password: text(&store, "pass")?.unwrap_or_default(),
        // never on without a password, as before
        update_enabled: store.get_u8("otaOn")?.unwrap_or(0) == 1 && !update_password.is_empty(),
        update_password,
        targets,
        report,
    })
}
