//! `Fancy2WLED`'s settings, web API and relay, independent of the platform: the firmware and the PC test server give it
//! a place to store settings, the network, and hand it HTTP requests and datagrams.

pub mod api;
mod apply;
mod govee;
mod json;
pub mod net;
mod num;
pub mod relay;
pub mod settings;
pub mod state;
pub mod store;
mod tables;
mod view;
pub mod wled;
