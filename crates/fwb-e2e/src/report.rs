//! Check results, counted per feature of `docs/rust-port/FEATURES.md`.

use std::collections::BTreeMap;
use std::fmt::{Display, Write as _};

/// Features listed in FEATURES.md.
pub(crate) const FEATURES: u8 = 42;

#[derive(Default)]
struct Tally {
    passed: u32,
    failed: u32,
}

#[derive(Default)]
pub(crate) struct Report {
    features: BTreeMap<u8, Tally>,
    failures: Vec<String>,
}

impl Report {
    /// Records one check; `detail` is shown when it fails.
    pub(crate) fn check(&mut self, feature: u8, name: &str, ok: bool, detail: impl Display) {
        let tally = self.features.entry(feature).or_default();
        if ok {
            tally.passed += 1;
        } else {
            tally.failed += 1;
            let line = format!("#{feature} {name}: {detail}");
            println!("  FAIL {line}");
            self.failures.push(line);
        }
    }

    pub(crate) fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    pub(crate) fn summary(&self) -> String {
        let passed: u32 = self.features.values().map(|t| t.passed).sum();
        let failed: u32 = self.features.values().map(|t| t.failed).sum();
        let failing: Vec<String> = self
            .features
            .iter()
            .filter(|(_, t)| t.failed > 0)
            .map(|(f, _)| f.to_string())
            .collect();
        let untested: Vec<String> = (1..=FEATURES)
            .filter(|f| !self.features.contains_key(f))
            .map(|f| f.to_string())
            .collect();
        let mut text = format!(
            "{passed} checks passed, {failed} failed.\nFeatures checked: {} of {FEATURES}.\n",
            self.features.len()
        );
        if !failing.is_empty() {
            let _ = writeln!(text, "Features with failures: {}.", failing.join(", "));
        }
        let _ = writeln!(text, "Not checked by this run: {}.", untested.join(", "));
        for line in &self.failures {
            let _ = writeln!(text, "  FAIL {line}");
        }
        text
    }
}
