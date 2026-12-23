//! Signs releases, on the maintainer's computer. The private key never leaves it: it is kept in the home folder,
//! encrypted with a passphrase, and only its public half is in the repository, built into the firmware.
//!
//! ```text
//! keygen          make the key pair (once)
//! sign v1.2.3     check the draft release CI made, sign it and publish it (needs the GitHub CLI, `gh`)
//! ```

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use ed25519_dalek::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ed25519_dalek::{Signer as _, SigningKey};
use fwb_app::release;
use pkcs8::LineEnding;
use sha2::{Digest as _, Sha256};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A passphrase shorter than this is not worth encrypting with.
const MIN_PASSPHRASE: usize = 12;

fn home() -> Res<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    Ok(PathBuf::from(home.ok_or("there is no home folder")?))
}

fn private_key_file() -> Res<PathBuf> {
    Ok(home()?.join(".fancy2wled").join("release-key.pem"))
}

fn public_key_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/fwb-app/release-key.pub")
}

/// Makes a key pair: the private half encrypted into `private`, the public half into `public`. Neither file may hold a
/// key already: losing the one the boards trust means every board has to be updated by hand.
fn make_key(private: &Path, public: &Path, passphrase: &str) -> Res<String> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(format!("the passphrase must have at least {MIN_PASSPHRASE} characters").into());
    }
    if private.exists() {
        return Err(format!("{} exists already; it is not replaced", private.display()).into());
    }
    if fs::read_to_string(public).is_ok_and(|text| !text.trim().is_empty()) {
        return Err(format!("{} holds a key already; it is not replaced", public.display()).into());
    }
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no random numbers: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    let pem = key
        .to_pkcs8_encrypted_pem(passphrase.as_bytes(), LineEnding::LF)
        .map_err(|e| format!("could not encrypt the key: {e}"))?;
    if let Some(folder) = private.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(private)?
        .write_all(pem.as_bytes())?;
    let hex = release::to_hex(key.verifying_key().as_bytes());
    fs::write(public, format!("{hex}\n"))?;
    Ok(hex)
}

fn load_key(private: &Path, passphrase: &str) -> Res<SigningKey> {
    let pem = fs::read_to_string(private).map_err(|e| format!("{}: {e}", private.display()))?;
    SigningKey::from_pkcs8_encrypted_pem(&pem, passphrase.as_bytes())
        .map_err(|_| "wrong passphrase, or not a key file".into())
}

/// Signs a release's description, after checking that it is the one for `tag`, that the image is the one it describes,
/// and that this key is the one the firmware trusts (`public`).
fn sign(key: &SigningKey, public: &str, tag: &str, description: &[u8], image: &[u8]) -> Res<String> {
    let trusted = release::key(public).ok_or("the tree holds no public key: run keygen first")?;
    let signature = release::to_hex(&key.sign(description).to_bytes());
    let release = release::verify(trusted, description, signature.as_bytes())?;
    if format!("v{}", release.version) != tag {
        return Err(format!("the description is for version {}, not {tag}", release.version).into());
    }
    let hash: [u8; 32] = Sha256::digest(image).into();
    if image.len() != release.size || hash != release.sha256 {
        return Err("the image is not the one the description gives the size and SHA-256 of".into());
    }
    Ok(signature)
}

fn gh(arguments: &[&str]) -> Res<()> {
    let status = Command::new("gh")
        .args(arguments)
        .status()
        .map_err(|e| format!("the GitHub CLI (gh) could not be started: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("gh {} failed", arguments.join(" ")).into())
    }
}

/// Fetches the draft release's description and image, signs, uploads the signature and publishes.
fn sign_release(tag: &str) -> Res<()> {
    let version = tag.strip_prefix('v').filter(|v| release::version(v).is_some());
    let image_name = release::image_name(version.ok_or("the tag has to look like v1.2.3")?);
    let folder = std::env::temp_dir().join(format!("fancy2wled-sign-{tag}"));
    fs::create_dir_all(&folder)?;
    let folder_text = folder.to_str().ok_or("the temporary folder's name is not text")?;
    gh(&[
        "release",
        "download",
        tag,
        "--dir",
        folder_text,
        "--clobber",
        "--pattern",
        "update.json",
        "--pattern",
        &image_name,
    ])?;
    let description = fs::read(folder.join("update.json"))?;
    let image = fs::read(folder.join(&image_name))?;
    println!(
        "About to sign:\n  {}  {} bytes",
        String::from_utf8_lossy(&description).trim(),
        image.len()
    );

    let passphrase = rpassword::prompt_password("Passphrase of the release key: ")?;
    let key = load_key(&private_key_file()?, &passphrase)?;
    let public = fs::read_to_string(public_key_file())?;
    let signature = sign(&key, &public, tag, &description, &image)?;
    let signature_file = folder.join("update.json.sig");
    fs::write(&signature_file, signature)?;
    let signature_text = signature_file
        .to_str()
        .ok_or("the temporary folder's name is not text")?;
    gh(&["release", "upload", tag, signature_text, "--clobber"])?;
    gh(&["release", "edit", tag, "--draft=false", "--latest"])?;
    fs::remove_dir_all(&folder)?;
    println!("{tag} is signed and published.");
    Ok(())
}

fn keygen() -> Res<()> {
    println!("This makes the key that releases are signed with. Choose a passphrase you do not use anywhere else.");
    println!("Without it, or without the key file, boards cannot be sent updates any more: back both up.");
    let first = rpassword::prompt_password("New passphrase: ")?;
    if rpassword::prompt_password("The same again: ")? != first {
        return Err("the two passphrases differ".into());
    }
    let private = private_key_file()?;
    let public = make_key(&private, &public_key_file(), &first)?;
    println!("Private key (keep it, never publish it): {}", private.display());
    println!("Public key, now in crates/fwb-app/release-key.pub (commit that): {public}");
    Ok(())
}

fn main() -> Res<()> {
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next()) {
        (Some("keygen"), None) => keygen(),
        (Some("sign"), Some(tag)) => sign_release(&tag),
        _ => Err("usage: keygen | sign <tag>".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("fwb-release-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_key_is_made_once_and_opens_only_with_its_passphrase() {
        let folder = folder("key");
        let (private, public) = (folder.join("key.pem"), folder.join("key.pub"));
        assert!(make_key(&private, &public, "short").is_err());
        let hex = make_key(&private, &public, "a passphrase for tests").unwrap();
        assert!(fs::read_to_string(&private).unwrap().contains("ENCRYPTED PRIVATE KEY"));
        assert_eq!(fs::read_to_string(&public).unwrap().trim(), hex);
        let key = load_key(&private, "a passphrase for tests").unwrap();
        assert_eq!(release::to_hex(key.verifying_key().as_bytes()), hex);
        assert!(load_key(&private, "another passphrase").is_err());
        assert!(
            make_key(&private, &public, "a passphrase for tests").is_err(),
            "not replaced"
        );
        assert!(
            make_key(&folder.join("other.pem"), &public, "a passphrase for tests").is_err(),
            "nor the public one"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_what_the_description_says_is_signed() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = release::to_hex(key.verifying_key().as_bytes());
        let image = b"an update image";
        let hash: [u8; 32] = Sha256::digest(image).into();
        let text = release::describe("1.2.3", image.len(), &hash);
        let signature = sign(&key, &public, "v1.2.3", text.as_bytes(), image).unwrap();
        let trusted = release::key(&public).unwrap();
        assert!(release::verify(trusted, text.as_bytes(), signature.as_bytes()).is_ok());
        assert!(
            sign(&key, &public, "v1.2.4", text.as_bytes(), image).is_err(),
            "another tag"
        );
        assert!(sign(&key, &public, "v1.2.3", text.as_bytes(), b"another image!!").is_err());
        let other = release::to_hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(
            sign(&key, &other, "v1.2.3", text.as_bytes(), image).is_err(),
            "not the trusted key"
        );
    }
}
