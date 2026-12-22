//! The setup page's files, compressed by the build script (`build.rs`).

/// One file as it is sent.
pub(crate) struct Asset {
    pub(crate) gzip: &'static [u8],
    /// Its `ETag`.
    pub(crate) tag: u32,
}

include!(concat!(env!("OUT_DIR"), "/assets.rs"));
