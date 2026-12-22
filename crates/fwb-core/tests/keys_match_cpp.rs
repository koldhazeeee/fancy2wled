//! The key list must match what the C++ firmware writes, or an upgraded board would lose settings. This test reads
//! `src/settings.cpp`; it goes when the C++ sources do.
#![expect(
    clippy::panic,
    reason = "a helper outside #[test]: source it cannot read must fail the test"
)]

use std::collections::BTreeSet;

use fwb_core::keys::{GLOBAL, Kind, TARGET};

const SETTINGS: &str = include_str!("../../../src/settings.cpp");

/// Every `prefs.put...` call: the key, whether it is per target, and how it is stored.
fn written() -> BTreeSet<(String, bool, &'static str)> {
    let mut keys = BTreeSet::new();
    for call in SETTINGS.split("prefs.put").skip(1) {
        let Some((method, argument)) = call.split_once('(') else {
            continue;
        };
        let kind = match method {
            "Int" => "I32",
            "Bool" => "Bool",
            "String" => "Text",
            "Float" => "F32",
            "Bytes" => "Blob",
            other => panic!("a new way of storing a value: put{other}"),
        };
        if let Some(rest) = argument.strip_prefix('"') {
            keys.insert((rest.split('"').next().unwrap_or_default().to_owned(), false, kind));
        } else if let Some(rest) = argument.strip_prefix("K(\"") {
            keys.insert((rest.split('"').next().unwrap_or_default().to_owned(), true, kind));
        } else if argument.starts_with("K((\"lS\"") {
            keys.extend((0..4).map(|side| (format!("lS{side}"), true, kind)));
        } else if argument.starts_with("key.c_str()") {
            // the calibrated table: `key = K("tbl4", i)`
            keys.insert(("tbl4".to_owned(), true, kind));
        } else {
            panic!("a key written in a way this test does not read: put{method}({argument:.40}");
        }
    }
    keys
}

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
    let written = written();
    let missing: Vec<_> = written.difference(&listed).collect();
    let extra: Vec<_> = listed.difference(&written).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "not listed: {missing:?}\nnot written by C++: {extra:?}"
    );
    assert_eq!(listed.len(), GLOBAL.len() + TARGET.len(), "a key is listed twice");
}
