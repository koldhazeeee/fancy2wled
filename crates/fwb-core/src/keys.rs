//! The settings stored in flash: every key and its type, as the C++ firmware writes them (see
//! `docs/rust-port/COMPATIBILITY.md`). A test compares this list with `src/settings.cpp`.

/// The flash namespace of the settings.
pub const NAMESPACE: &str = "fwb";
/// Targets a board can have; target 0 uses the bare key names, the others append their number.
pub const MAX_TARGETS: usize = 4;

/// How a value is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A signed 32-bit number.
    I32,
    /// A byte that is 0 or 1.
    Bool,
    /// A string.
    Text,
    /// A 4-byte little-endian float kept as a blob.
    F32,
    /// Raw bytes.
    Blob,
}

/// The keys every board has.
pub const GLOBAL: &[(&str, Kind)] = &[
    ("nT", Kind::I32),
    ("kBri", Kind::F32),
    ("kGam", Kind::F32),
    ("kSat", Kind::F32),
    ("kSmo", Kind::F32),
    ("kBoost", Kind::F32),
    ("kMot", Kind::I32),
    ("kAdp", Kind::I32),
    ("kSnap", Kind::Bool),
    ("kPred", Kind::Bool),
    ("kFade", Kind::I32),
    ("kFlash", Kind::I32),
    ("kDead", Kind::F32),
    ("kBcut", Kind::I32),
    ("kDith", Kind::Bool),
    ("kBsp", Kind::I32),
    ("kLvl", Kind::I32),
    ("kTmp", Kind::I32),
    ("kVib", Kind::I32),
    ("enabled", Kind::Bool),
    ("tvMode", Kind::I32),
    ("tvSecs", Kind::I32),
    ("mqOn", Kind::Bool),
    ("mqHost", Kind::Text),
    ("mqPort", Kind::I32),
    ("mqUser", Kind::Text),
    ("mqPass", Kind::Text),
    ("mqBase", Kind::Text),
    ("mqDisc", Kind::Text),
    ("perf", Kind::Bool),
    ("mqAmb", Kind::I32),
    ("otaOn", Kind::Bool),
    ("otaPass", Kind::Text),
    ("updAuto", Kind::Bool),
    ("pgPass", Kind::Text),
    ("kOut", Kind::I32),
    ("fps", Kind::I32),
    ("boxHost", Kind::Text),
    ("boxMir", Kind::Bool),
    ("boxLay", Kind::I32),
    ("ssid", Kind::Text),
    ("pass", Kind::Text),
];

/// The keys each target has.
pub const TARGET: &[(&str, Kind)] = &[
    ("tName", Kind::Text),
    ("tKind", Kind::I32),
    ("lSharp", Kind::I32),
    ("tSat", Kind::F32),
    ("lVivid", Kind::Bool),
    ("tDark", Kind::Bool),
    ("tBlur", Kind::I32),
    ("tOn", Kind::Bool),
    ("tTrim", Kind::F32),
    ("wHost", Kind::Text),
    ("wStart", Kind::I32),
    ("wCount", Kind::I32),
    ("wOn", Kind::Bool),
    ("wRestore", Kind::Bool),
    ("wBri", Kind::I32),
    ("whiteMin", Kind::Bool),
    ("lType", Kind::I32),
    ("lRight", Kind::Bool),
    ("lEdge", Kind::I32),
    ("lSf", Kind::I32),
    ("lSl", Kind::I32),
    ("lCorner", Kind::I32),
    ("lCcw", Kind::Bool),
    ("lS0", Kind::I32),
    ("lS1", Kind::I32),
    ("lS2", Kind::I32),
    ("lS3", Kind::I32),
    ("lShift", Kind::I32),
    ("tLin", Kind::Bool),
    ("tWr", Kind::F32),
    ("tWg", Kind::F32),
    ("tWb", Kind::F32),
    ("lSgl", Kind::I32),
    ("lSgz", Kind::I32),
    ("tbl4", Kind::Blob),
];

/// The longest key the flash store takes.
pub const MAX_KEY: usize = 15;

/// The name of a target's key, written into `buffer`. `None` for a target that does not exist.
#[must_use]
pub fn target_key<'a>(base: &str, target: usize, buffer: &'a mut [u8; MAX_KEY]) -> Option<&'a str> {
    if target >= MAX_TARGETS {
        return None;
    }
    let mut length = base.len();
    buffer.get_mut(..length)?.copy_from_slice(base.as_bytes());
    if target > 0 {
        *buffer.get_mut(length)? = b'0' + u8::try_from(target).ok()?;
        length += 1;
    }
    core::str::from_utf8(buffer.get(..length)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_keys() {
        let mut buffer = [0; MAX_KEY];
        assert_eq!(target_key("wHost", 0, &mut buffer), Some("wHost"));
        assert_eq!(target_key("wHost", 3, &mut buffer), Some("wHost3"));
        assert_eq!(target_key("wHost", 4, &mut buffer), None);
        for (name, _) in TARGET {
            assert!(
                target_key(name, MAX_TARGETS - 1, &mut buffer).is_some(),
                "{name} is too long"
            );
        }
    }
}
