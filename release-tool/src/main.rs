//! Signs releases, on the maintainer's computer. The private key never leaves it: it is kept in the home folder,
//! encrypted with a passphrase, and only its public half is in the repository, built into the firmware.
//!
//! ```text
//! keygen          make the key pair (once)
//! sign v1.2.3     check that the draft release holds what CI built from the tag, sign it and publish it
//!                 (needs git and the GitHub CLI, `gh`)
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

/// The name the release workflow keeps the files it built under.
const ARTIFACT: &str = "firmware-rust";
/// What a release may hold besides the built files.
const ALSO_IN_A_RELEASE: [&str; 4] = [
    "LICENSE",
    "THIRD_PARTY_LICENSES.txt",
    "THIRD_PARTY_NOTICES.md",
    "update.json.sig",
];

/// Runs `git` or `gh` in the repository and returns what it printed.
fn run(program: &str, arguments: &[&str]) -> Res<String> {
    let output = Command::new(program)
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("{program} could not be started: {e}"))?;
    if !output.status.success() {
        return Err(format!("{program} {} failed", arguments.join(" ")).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn text(path: &Path) -> Res<&str> {
    path.to_str().ok_or_else(|| "a folder's name is not text".into())
}

/// The names of the files the release workflow builds for a version.
fn built_files(version: &str) -> Res<[String; 4]> {
    let image = release::image_name(version);
    let stem = image
        .strip_suffix(".bin")
        .ok_or("the image's name does not end in .bin")?;
    let install = format!("{stem}-install.bin");
    Ok([image, install, "update.json".to_owned(), "SHA256SUMS.txt".to_owned()])
}

/// The successful run that built `commit`, out of `gh run list`'s answer.
fn run_for(runs: &str, commit: &str) -> Option<u64> {
    let runs: serde_json::Value = serde_json::from_str(runs).ok()?;
    runs.as_array()?
        .iter()
        .find(|run| {
            run.get("headSha").and_then(serde_json::Value::as_str) == Some(commit)
                && run.get("conclusion").and_then(serde_json::Value::as_str) == Some("success")
        })?
        .get("databaseId")?
        .as_u64()
}

/// A file in the release that is neither built by the workflow nor expected beside those.
fn unexpected<'a>(assets: &'a str, built: &[String]) -> Option<&'a str> {
    assets
        .lines()
        .map(str::trim)
        .find(|name| !name.is_empty() && !built.iter().any(|b| b == name) && !ALSO_IN_A_RELEASE.contains(name))
}

/// Every one of the release's files is, byte for byte, the one the workflow built.
fn same_as_built(release_folder: &Path, built_folder: &Path, names: &[String]) -> Res<()> {
    for name in names {
        let offered = fs::read(release_folder.join(name)).map_err(|e| format!("{name} in the release: {e}"))?;
        let built = fs::read(built_folder.join(name)).map_err(|e| format!("{name} from the workflow: {e}"))?;
        if offered != built {
            return Err(format!(
                "{name} in the release is not the file the workflow built. Nothing was signed. Someone or something \
                 changed it: delete the release and look at your GitHub account."
            )
            .into());
        }
    }
    Ok(())
}

fn download_release(tag: &str, names: &[String], into: &Path) -> Res<()> {
    let mut arguments = vec!["release", "download", tag, "--dir", text(into)?, "--clobber"];
    for name in names {
        arguments.push("--pattern");
        arguments.push(name);
    }
    run("gh", &arguments).map(drop)
}

/// A new folder of its own, which nothing else can have filled beforehand.
fn work_folder(tag: &str) -> Res<PathBuf> {
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|e| format!("no random numbers: {e}"))?;
    let folder = std::env::temp_dir().join(format!("fancy2wled-sign-{tag}-{}", release::to_hex(&random)));
    fs::create_dir(&folder)?;
    Ok(folder)
}

/// Checks that the draft release holds exactly what CI built from the tagged commit, signs, uploads the signature and
/// publishes.
fn sign_release(tag: &str) -> Res<()> {
    let version = tag
        .strip_prefix('v')
        .filter(|v| release::version(v).is_some())
        .ok_or("the tag has to look like v1.2.3")?;
    let names = built_files(version)?;

    // the commit of the tag as it is on this computer: moving the tag on GitHub changes nothing here
    let commit = run("git", &["rev-parse", "--verify", &format!("{tag}^{{commit}}")])?;
    let subject = run("git", &["log", "-1", "--format=%h %s", &commit])?;
    let runs = run(
        "gh",
        &[
            "run",
            "list",
            "--workflow",
            "release.yml",
            "--branch",
            tag,
            "--json",
            "databaseId,headSha,conclusion",
        ],
    )?;
    let built_by =
        run_for(&runs, &commit).ok_or("no successful run of the release workflow built the commit your tag names")?;
    let assets = run(
        "gh",
        &["release", "view", tag, "--json", "assets", "--jq", ".assets[].name"],
    )?;
    if let Some(name) = unexpected(&assets, &names) {
        return Err(format!("the release holds {name}, which the workflow did not build. Nothing was signed.").into());
    }

    let folder = work_folder(tag)?;
    let (offered, built) = (folder.join("release"), folder.join("built"));
    download_release(tag, &names, &offered)?;
    run(
        "gh",
        &[
            "run",
            "download",
            &built_by.to_string(),
            "--name",
            ARTIFACT,
            "--dir",
            text(&built)?,
        ],
    )?;
    same_as_built(&offered, &built, &names)?;

    let [image_name, ..] = &names;
    let description = fs::read(built.join("update.json"))?;
    let image = fs::read(built.join(image_name))?;
    println!("The release's files are the ones CI built from: {subject}");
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
    run("gh", &["release", "upload", tag, text(&signature_file)?, "--clobber"])?;
    run("gh", &["release", "edit", tag, "--draft=false", "--latest"])?;

    // once more, as people will now get them
    let published = folder.join("published");
    download_release(tag, &names, &published)?;
    same_as_built(&published, &built, &names)?;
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
    fn only_a_successful_run_of_the_tagged_commit_counts() {
        let runs = r#"[{"databaseId":7,"headSha":"aaa","conclusion":"failure"},
            {"databaseId":8,"headSha":"bbb","conclusion":"success"},
            {"databaseId":9,"headSha":"aaa","conclusion":"success"}]"#;
        assert_eq!(run_for(runs, "aaa"), Some(9));
        assert_eq!(run_for(runs, "ccc"), None);
        assert_eq!(run_for("not json", "aaa"), None);
    }

    #[test]
    fn a_release_holding_anything_else_is_not_signed() {
        let names = built_files("1.2.3").unwrap();
        assert_eq!(names[1], "fancy2wled-atoms3-1.2.3-install.bin");
        let expected =
            "fancy2wled-atoms3-1.2.3.bin\nfancy2wled-atoms3-1.2.3-install.bin\nupdate.json\nSHA256SUMS.txt\nLICENSE\n";
        assert_eq!(unexpected(expected, &names), None);
        assert_eq!(
            unexpected("update.json\nfaster-firmware.bin", &names),
            Some("faster-firmware.bin")
        );

        let folder = folder("same");
        let (offered, built) = (folder.join("release"), folder.join("built"));
        for side in [&offered, &built] {
            fs::create_dir(side).unwrap();
            for name in &names {
                fs::write(side.join(name), name).unwrap();
            }
        }
        assert!(same_as_built(&offered, &built, &names).is_ok());
        fs::write(offered.join(&names[1]), "swapped").unwrap();
        let why = same_as_built(&offered, &built, &names).unwrap_err().to_string();
        assert!(
            why.starts_with("fancy2wled-atoms3-1.2.3-install.bin in the release is not"),
            "{why}"
        );
        fs::remove_file(offered.join(&names[0])).unwrap();
        assert!(same_as_built(&offered, &built, &names).is_err());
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
