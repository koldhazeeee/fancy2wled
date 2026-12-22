//! The test suites, in the order they run.

mod config;
mod govee;
mod lifecycle;
mod mqtt;
mod output;
mod persist;
mod reboot;
mod snapshots;
mod temporal;
mod web;

use crate::{Context, Res};

pub(crate) struct Suite {
    pub(crate) name: &'static str,
    /// The feature a crash of the whole suite is counted against.
    pub(crate) feature: u8,
    pub(crate) writes_flash: bool,
    pub(crate) run: fn(&mut Context) -> Res<()>,
}

const fn preview(name: &'static str, feature: u8, run: fn(&mut Context) -> Res<()>) -> Suite {
    Suite {
        name,
        feature,
        writes_flash: false,
        run,
    }
}

const fn flash(name: &'static str, feature: u8, run: fn(&mut Context) -> Res<()>) -> Suite {
    Suite {
        name,
        feature,
        writes_flash: true,
        run,
    }
}

pub(crate) const ALL: &[Suite] = &[
    preview("web", 30, web::run),
    preview("config", 31, config::run),
    preview("output", 7, output::run),
    preview("snapshots", 13, snapshots::run),
    preview("temporal", 20, temporal::run),
    preview("lifecycle", 24, lifecycle::run),
    preview("govee", 28, govee::run),
    flash("persist", 32, persist::run),
    flash("mqtt", 35, mqtt::run),
    flash("reboot", 40, reboot::run),
];
