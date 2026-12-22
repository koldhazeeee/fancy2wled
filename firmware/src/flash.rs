//! The settings and Govee records in flash (NVS), with the C++ firmware's namespaces, keys and types, so a board keeps
//! everything across an update and can be taken back.

use std::sync::{Mutex, MutexGuard, PoisonError};

use esp_idf_svc::nvs::{EspDefaultNvs, EspDefaultNvsPartition, EspNvs};
use esp_idf_svc::sys::EspError;
use fwb_app::net::{GoveeSessions, GoveeState};
use fwb_app::store::{Store, Stored};
use fwb_core::keys::{Kind, NAMESPACE};

/// The Govee lights' state from before a stream.
const SESSIONS: &str = "fwbgv";
/// The phone calibration's certificate (C++ only): left alone, erased by a factory reset.
const CERTIFICATE: &str = "fwb_tls";

fn text(nvs: &EspDefaultNvs, key: &str) -> Option<String> {
    let length = nvs.str_len(key).ok().flatten()?;
    let mut buffer = vec![0; length + 1];
    nvs.get_str(key, &mut buffer).ok().flatten().map(str::to_owned)
}

fn blob(nvs: &EspDefaultNvs, key: &str) -> Option<Vec<u8>> {
    let length = nvs.blob_len(key).ok().flatten()?;
    let mut buffer = vec![0; length];
    nvs.get_blob(key, &mut buffer).ok().flatten()?;
    Some(buffer)
}

/// The settings namespace.
pub(crate) struct FlashStore {
    partition: EspDefaultNvsPartition,
    settings: EspDefaultNvs,
}

impl FlashStore {
    pub(crate) fn open(partition: EspDefaultNvsPartition) -> Result<Self, EspError> {
        let settings = EspNvs::new(partition.clone(), NAMESPACE, true)?;
        Ok(Self { partition, settings })
    }
}

impl Store for FlashStore {
    fn read(&self, key: &str, kind: Kind) -> Option<Stored> {
        let nvs = &self.settings;
        match kind {
            Kind::I32 => nvs.get_i32(key).ok().flatten().map(Stored::I32),
            Kind::Bool => nvs.get_u8(key).ok().flatten().map(|v| Stored::Bool(v != 0)),
            Kind::Text => text(nvs, key).map(Stored::Text),
            // Arduino kept floats as 4-byte blobs
            Kind::F32 => {
                let bytes: [u8; 4] = blob(nvs, key)?.try_into().ok()?;
                Some(Stored::F32(f32::from_le_bytes(bytes)))
            }
            Kind::Blob => blob(nvs, key).map(Stored::Blob),
        }
    }

    fn write(&mut self, key: &str, value: Stored) -> Result<(), String> {
        let kind = match value {
            Stored::I32(_) => Kind::I32,
            Stored::Bool(_) => Kind::Bool,
            Stored::Text(_) => Kind::Text,
            Stored::F32(_) => Kind::F32,
            Stored::Blob(_) => Kind::Blob,
        };
        // a save writes every key, and the wrapper erases a text or blob before writing it: unchanged ones are left
        // alone, so a save wears only what changed
        if self.read(key, kind).as_ref() == Some(&value) {
            return Ok(());
        }
        let nvs = &self.settings;
        match value {
            Stored::I32(v) => nvs.set_i32(key, v),
            Stored::Bool(v) => nvs.set_u8(key, u8::from(v)),
            Stored::Text(v) => nvs.set_str(key, &v),
            Stored::F32(v) => nvs.set_blob(key, &v.to_le_bytes()),
            Stored::Blob(v) => nvs.set_blob(key, &v),
        }
        .map_err(|e| e.to_string())
    }

    fn remove(&mut self, key: &str) {
        if let Err(error) = self.settings.remove(key) {
            log::warn!("removing {key}: {error}");
        }
    }

    fn clear(&mut self) {
        let certificate = EspNvs::new(self.partition.clone(), CERTIFICATE, true);
        let erased = self
            .settings
            .erase_all()
            .and_then(|()| certificate.and_then(|c: EspDefaultNvs| c.erase_all()));
        if let Err(error) = erased {
            log::error!("factory reset: {error}");
        }
    }
}

/// The record of each Govee target.
pub(crate) struct FlashSessions(Mutex<EspDefaultNvs>);

impl FlashSessions {
    pub(crate) fn open(partition: EspDefaultNvsPartition) -> Result<Self, EspError> {
        Ok(Self(Mutex::new(EspNvs::new(partition, SESSIONS, true)?)))
    }

    fn nvs(&self) -> MutexGuard<'_, EspDefaultNvs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GoveeSessions for FlashSessions {
    fn load(&self, target: usize) -> Option<(String, GoveeState)> {
        let nvs = self.nvs();
        let host = text(&nvs, &format!("h{target}")).filter(|h| !h.is_empty())?;
        let number = |key: &str| nvs.get_i32(&format!("{key}{target}")).ok().flatten();
        let on = number("o")? != 0;
        let [_, r, g, b] = number("c").unwrap_or(0).to_be_bytes();
        Some((
            host,
            GoveeState {
                on,
                brightness: number("b").unwrap_or(0),
                colour: [r, g, b],
            },
        ))
    }

    fn save(&self, target: usize, host: &str, state: GoveeState) {
        let nvs = self.nvs();
        let [r, g, b] = state.colour;
        let colour = i32::from_be_bytes([0, r, g, b]);
        let name = format!("h{target}");
        let mut result = Ok(());
        if text(&nvs, &name).as_deref() != Some(host) {
            result = nvs.set_str(&name, host);
        }
        for (key, value) in [("o", i32::from(state.on)), ("b", state.brightness), ("c", colour)] {
            let key = format!("{key}{target}");
            if nvs.get_i32(&key).ok().flatten() != Some(value) {
                result = result.and(nvs.set_i32(&key, value));
            }
        }
        if let Err(error) = result {
            log::warn!("keeping a light's state: {error}");
        }
    }

    fn clear(&self, target: usize) {
        let nvs = self.nvs();
        if nvs.str_len(&format!("h{target}")).ok().flatten().is_none() {
            return;
        }
        for key in ["h", "o", "b", "c"] {
            if let Err(error) = nvs.remove(&format!("{key}{target}")) {
                log::warn!("forgetting a light's state: {error}");
            }
        }
    }
}
