//! The key list must match what the C++ firmware (up to 0.5.4) wrote, or an upgraded board would lose settings. The
//! list below was read from its `src/settings.cpp` when the C++ sources were removed.

use std::collections::BTreeSet;

use fwb_core::keys::{GLOBAL, Kind, TARGET};

/// The key, whether there is one per target, and how it is stored.
const WRITTEN: &[(&str, bool, &str)] = &[
    ("boxHost", false, "Text"),
    ("boxLay", false, "I32"),
    ("boxMir", false, "Bool"),
    ("enabled", false, "Bool"),
    ("fps", false, "I32"),
    ("kAdp", false, "I32"),
    ("kBcut", false, "I32"),
    ("kBoost", false, "F32"),
    ("kBri", false, "F32"),
    ("kBsp", false, "I32"),
    ("kDead", false, "F32"),
    ("kDith", false, "Bool"),
    ("kFade", false, "I32"),
    ("kFlash", false, "I32"),
    ("kGam", false, "F32"),
    ("kLvl", false, "I32"),
    ("kMot", false, "I32"),
    ("kOut", false, "I32"),
    ("kPred", false, "Bool"),
    ("kSat", false, "F32"),
    ("kSmo", false, "F32"),
    ("kSnap", false, "Bool"),
    ("kTmp", false, "I32"),
    ("kVib", false, "I32"),
    ("mqAmb", false, "I32"),
    ("mqBase", false, "Text"),
    ("mqDisc", false, "Text"),
    ("mqHost", false, "Text"),
    ("mqOn", false, "Bool"),
    ("mqPass", false, "Text"),
    ("mqPort", false, "I32"),
    ("mqUser", false, "Text"),
    ("nT", false, "I32"),
    ("otaOn", false, "Bool"),
    ("otaPass", false, "Text"),
    ("pass", false, "Text"),
    ("perf", false, "Bool"),
    ("pgPass", false, "Text"),
    ("ssid", false, "Text"),
    ("tvMode", false, "I32"),
    ("tvSecs", false, "I32"),
    ("lCcw", true, "Bool"),
    ("lCorner", true, "I32"),
    ("lEdge", true, "I32"),
    ("lRight", true, "Bool"),
    ("lS0", true, "I32"),
    ("lS1", true, "I32"),
    ("lS2", true, "I32"),
    ("lS3", true, "I32"),
    ("lSf", true, "I32"),
    ("lSgl", true, "I32"),
    ("lSgz", true, "I32"),
    ("lSharp", true, "I32"),
    ("lShift", true, "I32"),
    ("lSl", true, "I32"),
    ("lType", true, "I32"),
    ("lVivid", true, "Bool"),
    ("tBlur", true, "I32"),
    ("tDark", true, "Bool"),
    ("tKind", true, "I32"),
    ("tLin", true, "Bool"),
    ("tName", true, "Text"),
    ("tOn", true, "Bool"),
    ("tSat", true, "F32"),
    ("tTrim", true, "F32"),
    ("tWb", true, "F32"),
    ("tWg", true, "F32"),
    ("tWr", true, "F32"),
    ("tbl4", true, "Blob"),
    ("wBri", true, "I32"),
    ("wCount", true, "I32"),
    ("wHost", true, "Text"),
    ("wOn", true, "Bool"),
    ("wRestore", true, "Bool"),
    ("wStart", true, "I32"),
    ("whiteMin", true, "Bool"),
];

/// Keys added since: the C++ firmware ignores them.
const ADDED: &[(&str, bool, &str)] = &[("updAuto", false, "Bool")];

#[test]
fn every_key_and_type_matches() {
    let name = |kind: Kind| match kind {
        Kind::I32 => "I32",
        Kind::Bool => "Bool",
        Kind::Text => "Text",
        Kind::F32 => "F32",
        Kind::Blob => "Blob",
    };
    let listed: BTreeSet<(String, bool, &str)> = GLOBAL
        .iter()
        .map(|&(key, kind)| (key.to_owned(), false, name(kind)))
        .chain(TARGET.iter().map(|&(key, kind)| (key.to_owned(), true, name(kind))))
        .collect();
    let written: BTreeSet<(String, bool, &str)> = WRITTEN
        .iter()
        .chain(ADDED)
        .map(|&(key, per_target, kind)| (key.to_owned(), per_target, kind))
        .collect();
    let missing: Vec<_> = written.difference(&listed).collect();
    let extra: Vec<_> = listed.difference(&written).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "not listed: {missing:?}\nneither written by C++ nor added since: {extra:?}"
    );
    assert_eq!(listed.len(), GLOBAL.len() + TARGET.len(), "a key is listed twice");
}
