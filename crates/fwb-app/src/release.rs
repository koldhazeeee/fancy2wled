//! What a board believes about a release on the internet. Each release carries `update.json` (the version, size and
//! SHA-256 of the update image) and `update.json.sig`, its Ed25519 signature made with a key that is not on GitHub.
//! Nothing is installed unless the signature is that key's and the image matches what was signed.

use std::fmt::Write as _;

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{Value, json};

/// Where releases are published.
pub const RELEASES: &str = "https://github.com/koldhazeeee/fancy2wled/releases";
/// What the description has to be about.
const PRODUCT: &str = "fancy2wled-atoms3";
/// The release key this firmware trusts, as hex; empty in a tree that has none yet.
const BUILT_IN_KEY: &str = include_str!("../release-key.pub");

/// The most of a description or signature that is read.
pub const MAX_DESCRIPTION: usize = 1024;

/// A version as releases are numbered: `1.2.3`, or `1.2.3-something` for a build before 1.2.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    numbers: [u32; 3],
    /// Sorts after every build with a suffix.
    released: bool,
}

/// Reads a version; `None` when it is not one.
#[must_use]
pub fn version(text: &str) -> Option<Version> {
    let (numbers, suffix) = match text.split_once('-') {
        Some((numbers, suffix)) => (numbers, Some(suffix)),
        None => (text, None),
    };
    let mut parts = numbers.split('.');
    let mut next = || {
        let part = parts.next()?;
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| part.parse::<u32>().ok()).flatten()
    };
    let numbers = [next()?, next()?, next()?];
    // it ends up in a file name and an address
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.');
    (parts.next().is_none() && suffix.is_none_or(word)).then_some(Version {
        numbers,
        released: suffix.is_none(),
    })
}

/// A release that passed every check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Its version, without a `v`.
    pub version: String,
    /// The update image's length.
    pub size: usize,
    /// The update image's SHA-256.
    pub sha256: [u8; 32],
}

/// The public key releases are signed with.
#[derive(Clone, Copy, Debug)]
pub struct Key(VerifyingKey);

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim().as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.as_chunks::<2>().0) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// Writes bytes as lower-case hex.
#[must_use]
pub fn to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, b| {
            // writing to a String cannot fail
            let _ = write!(text, "{b:02x}");
            text
        })
}

/// A public key written as 64 hex digits.
#[must_use]
pub fn key(text: &str) -> Option<Key> {
    VerifyingKey::from_bytes(&hex::<32>(text)?).ok().map(Key)
}

/// The key this firmware was built with, if the tree had one.
#[must_use]
pub fn built_in_key() -> Option<Key> {
    key(BUILT_IN_KEY)
}

/// The update image's name in a release.
#[must_use]
pub fn image_name(version: &str) -> String {
    format!("{PRODUCT}-{version}.bin")
}

/// Where the newest release's description is.
#[must_use]
pub fn description_url(base: &str) -> String {
    format!("{base}/latest/download/update.json")
}

/// Where the newest release's signature is.
#[must_use]
pub fn signature_url(base: &str) -> String {
    format!("{base}/latest/download/update.json.sig")
}

/// Where a release's update image is: by its own tag, so a release published meanwhile changes nothing.
#[must_use]
pub fn image_url(base: &str, version: &str) -> String {
    format!("{base}/download/v{version}/{}", image_name(version))
}

/// The description of a release, exactly as it is signed.
#[must_use]
pub fn describe(version: &str, size: usize, sha256: &[u8; 32]) -> String {
    let doc = json!({ "product": PRODUCT, "version": version, "size": size, "sha256": to_hex(sha256) });
    format!("{doc}\n")
}

/// Checks a description against its signature.
///
/// # Errors
///
/// Says why the release is not to be installed.
pub fn verify(key: Key, description: &[u8], signature: &[u8]) -> Result<Release, &'static str> {
    const UNSIGNED: &str = "The release is not signed with the key this firmware trusts. Nothing was installed.";
    const UNREADABLE: &str = "The release's description could not be read.";
    let signature = core::str::from_utf8(signature)
        .ok()
        .and_then(hex::<64>)
        .ok_or(UNSIGNED)?;
    key.0
        .verify_strict(description, &Signature::from_bytes(&signature))
        .map_err(|_| UNSIGNED)?;
    let doc: Value = serde_json::from_slice(description).map_err(|_| UNREADABLE)?;
    if doc.get("product").and_then(Value::as_str) != Some(PRODUCT) {
        return Err("The release is for another product.");
    }
    let text = doc.get("version").and_then(Value::as_str).ok_or(UNREADABLE)?;
    version(text).ok_or(UNREADABLE)?;
    let size = doc
        .get("size")
        .and_then(Value::as_u64)
        .and_then(|size| usize::try_from(size).ok())
        .ok_or(UNREADABLE)?;
    let sha256 = doc
        .get("sha256")
        .and_then(Value::as_str)
        .and_then(hex::<32>)
        .ok_or(UNREADABLE)?;
    Ok(Release {
        version: text.to_owned(),
        size,
        sha256,
    })
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    fn signer(seed: u8) -> (SigningKey, Key) {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        let public = key(&to_hex(signing.verifying_key().as_bytes())).unwrap();
        (signing, public)
    }

    fn sign(signing: &SigningKey, message: &str) -> Vec<u8> {
        to_hex(&signing.sign(message.as_bytes()).to_bytes()).into_bytes()
    }

    #[test]
    fn the_tree_holds_a_release_key_that_can_be_read() {
        // without one no board built from this tree could update from a release
        assert!(built_in_key().is_some());
    }

    #[test]
    fn versions_are_compared_by_number() {
        let v = |text| version(text).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.0"));
        assert!(v("0.7.0") > v("0.7.0-dev"));
        assert!(v("0.7.0-dev") > v("0.6.0"));
        assert_eq!(v("0.7.0"), v("0.7.0"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "1.2.3-",
            "1..3",
            "+1.2.3",
            "1.2.3-../x",
            "1.2.3-a b",
        ] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_signed_release_is_believed() {
        let (signing, public) = signer(1);
        let text = describe("0.7.0", 1234, &[0xAB; 32]);
        let release = verify(public, text.as_bytes(), &sign(&signing, &text)).unwrap();
        assert_eq!(
            release,
            Release {
                version: "0.7.0".to_owned(),
                size: 1234,
                sha256: [0xAB; 32]
            }
        );
    }

    #[test]
    fn nothing_else_is() {
        let (signing, public) = signer(1);
        let text = describe("0.7.0", 1234, &[0xAB; 32]);
        let signature = sign(&signing, &text);
        // signed by someone else
        let (other, _) = signer(2);
        assert!(verify(public, text.as_bytes(), &sign(&other, &text)).is_err());
        // changed after signing
        let changed = text.replace("0.7.0", "0.7.1");
        assert!(verify(public, changed.as_bytes(), &signature).is_err());
        assert!(verify(public, text.as_bytes(), b"").is_err());
        assert!(verify(public, text.as_bytes(), &signature[..126]).is_err());
        // properly signed, but not a release of this
        for wrong in [
            text.replace(PRODUCT, "something-else"),
            text.replace("0.7.0", "../.."),
            "not json".to_owned(),
        ] {
            assert!(
                verify(public, wrong.as_bytes(), &sign(&signing, &wrong)).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn links_are_built_from_the_version_alone() {
        assert_eq!(
            image_url("https://example.invalid/releases", "0.7.0"),
            "https://example.invalid/releases/download/v0.7.0/fancy2wled-atoms3-0.7.0.bin"
        );
    }
}
