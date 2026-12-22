//! `Fancy2WLED`'s settings and web API, independent of the platform: the firmware and the PC test server give it a
//! place to store settings and hand it HTTP requests.

pub mod api;
mod apply;
mod json;
pub mod settings;
pub mod state;
pub mod store;
mod tables;
mod view;
