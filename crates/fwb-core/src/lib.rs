//! Portable core of `Fancy2WLED`: Sync Box datagrams in, pixel data out.
//!
//! No I/O, no allocation and no `unsafe`, so it builds for the ESP32-S3 and for a PC. It is checked against the same
//! golden vectors (`test/golden.txt`) as the C++ firmware it replaces.
#![no_std]

#[cfg(test)]
extern crate std;

pub mod auth;
pub mod ddp;
pub mod frame;
pub mod ident;
pub mod image;
pub mod keys;
pub mod layout;
pub mod look;
pub mod mix;
mod num;
pub mod single;
