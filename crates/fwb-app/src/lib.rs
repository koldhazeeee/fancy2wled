//! `Fancy2WLED`'s settings, web API and relay, independent of the platform: the firmware and the PC test server give it
//! a place to store settings, the network, and hand it HTTP requests and datagrams.

pub mod api;
mod apply;
mod assets;
pub mod boot;
mod govee;
pub mod ha;
mod json;
pub mod net;
mod num;
pub mod online;
pub mod relay;
pub mod release;
pub mod settings;
pub mod state;
pub mod store;
mod tables;
pub mod update;
mod view;
#[cfg(test)]
mod web_tests;
pub mod wled;

/// Hands the settings to the relay when they changed.
pub(crate) fn sync<S: store::Store>(app: &state::App<S>, relay: &std::sync::Mutex<relay::Relay>) {
    let lock = || relay.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if lock().generation() == app.generation() {
        return;
    }
    // built before the lock is taken: laying out every strip takes a while, and the lights wait for the lock
    let config = app.relay_config();
    lock().configure(config);
}
