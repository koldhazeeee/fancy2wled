//! Where settings are kept: the flash store on the board, memory (and a file) on a PC. Values are typed as the C++
//! firmware wrote them (`fwb_core::keys`), and reading a key as another type finds nothing, as with the flash store.

use std::collections::BTreeMap;

use fwb_core::keys::Kind;
use serde_json::{Map, Value, json};

/// One stored value.
#[derive(Clone, Debug, PartialEq)]
pub enum Stored {
    /// A signed 32-bit number.
    I32(i32),
    /// A switch.
    Bool(bool),
    /// A string.
    Text(String),
    /// A float, kept by the flash store as a 4-byte blob.
    F32(f32),
    /// Raw bytes.
    Blob(Vec<u8>),
}

/// A settings store: one namespace of keys.
pub trait Store: Send {
    /// The value under `key`, when it is there and of this kind.
    fn read(&self, key: &str, kind: Kind) -> Option<Stored>;
    /// Writes a value.
    ///
    /// # Errors
    ///
    /// Says why the value could not be kept.
    fn write(&mut self, key: &str, value: Stored) -> Result<(), String>;
    /// Removes a key; a missing one is fine.
    fn remove(&mut self, key: &str);
    /// Removes every key (factory reset).
    fn clear(&mut self);
}

/// Settings in memory.
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    values: BTreeMap<String, Stored>,
}

impl Stored {
    fn kind_fits(&self, kind: Kind) -> bool {
        match self {
            Self::I32(_) => kind == Kind::I32,
            Self::Bool(_) => kind == Kind::Bool,
            Self::Text(_) => kind == Kind::Text,
            Self::F32(_) => kind == Kind::F32,
            Self::Blob(_) => kind == Kind::Blob,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::I32(v) => json!({ "i32": v }),
            Self::Bool(v) => json!({ "bool": v }),
            Self::Text(v) => json!({ "str": v }),
            Self::F32(v) => json!({ "f32": f64::from(*v) }), // exact, not as the web API shows it
            Self::Blob(v) => json!({ "blob": crate::json::hex(v) }),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let (kind, v) = value.as_object()?.iter().next()?;
        match kind.as_str() {
            "i32" => Some(Self::I32(i32::try_from(v.as_i64()?).ok()?)),
            "bool" => Some(Self::Bool(v.as_bool()?)),
            "str" => Some(Self::Text(v.as_str()?.to_owned())),
            "f32" => Some(Self::F32(crate::json::as_f32(v))),
            "blob" => Some(Self::Blob(crate::json::unhex(v.as_str()?)?)),
            _ => None,
        }
    }
}

impl MemoryStore {
    /// The contents, for keeping in a file: `{"key": {"i32": 4}, ...}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::Object(
            self.values
                .iter()
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect::<Map<_, _>>(),
        )
    }

    /// Reads what [`MemoryStore::to_json`] wrote; entries it does not understand are left out.
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let entries = value.as_object().into_iter().flatten();
        let values = entries
            .filter_map(|(k, v)| Some((k.clone(), Stored::from_json(v)?)))
            .collect();
        Self { values }
    }
}

impl Store for MemoryStore {
    fn read(&self, key: &str, kind: Kind) -> Option<Stored> {
        self.values.get(key).filter(|v| v.kind_fits(kind)).cloned()
    }

    fn write(&mut self, key: &str, value: Stored) -> Result<(), String> {
        self.values.insert(key.to_owned(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    fn clear(&mut self) {
        self.values.clear();
    }
}
