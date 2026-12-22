//! Compresses the setup page's files (`web/`) into what is embedded and sent, with an `ETag` made from the content, so
//! a new firmware's page is picked up at once. The output is reproducible (no time in the gzip header).

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;

use flate2::{Compression, GzBuilder};

const PAGES: [(&str, &str); 2] = [("INDEX", "index.html"), ("STYLE", "style.css")];

/// FNV-1a, never zero.
fn tag(data: &[u8]) -> u32 {
    let hash = data
        .iter()
        .fold(2_166_136_261_u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(16_777_619));
    hash.max(1)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let web = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?).join("../../web");
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    let mut code = String::new();
    for (name, file) in PAGES {
        let path = web.join(file);
        println!("cargo::rerun-if-changed={}", path.display());
        let mut encoder = GzBuilder::new().mtime(0).write(Vec::new(), Compression::best());
        encoder.write_all(&std::fs::read(&path)?)?;
        let gzip = encoder.finish()?;
        std::fs::write(out.join(format!("{file}.gz")), &gzip)?;
        let tag = tag(&gzip);
        writeln!(
            code,
            "pub(crate) const {name}: Asset = Asset {{\n    gzip: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}.gz\")),\n    tag: 0x{:04x}_{:04x},\n}};",
            tag >> 16,
            tag & 0xFFFF
        )?;
    }
    std::fs::write(out.join("assets.rs"), code)?;
    Ok(())
}
