//! Keeping the board's own settings safe: a copy is written before anything runs and put back at the end.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::board::Board;
use crate::{Context, Res};

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e")
}

fn path(id: &str, what: &str) -> PathBuf {
    folder().join(format!("{id}-{what}.json"))
}

/// Saves the settings and the export (which holds the calibrated tables), and notes that a restore is owed.
pub(crate) fn save(board: &Board, id: &str) -> Res<Value> {
    if path(id, "restore-owed").exists() {
        return Err("an earlier run did not finish: run `fwb-e2e <board> restore` first".into());
    }
    board.revert()?;
    let config = board.config()?;
    let export = board.post_ok("/api/export", &json!({}))?;
    std::fs::create_dir_all(folder())?;
    std::fs::write(path(id, "config"), serde_json::to_vec_pretty(&config)?)?;
    std::fs::write(path(id, "export"), serde_json::to_vec_pretty(&export)?)?;
    std::fs::write(path(id, "restore-owed"), b"")?;
    Ok(config)
}

fn read(id: &str, what: &str) -> Res<Value> {
    Ok(serde_json::from_slice(&std::fs::read(path(id, what))?)?)
}

/// Derived values are recomputed by the relay and may differ in rounding.
pub(crate) fn settings_only(config: &Value) -> Value {
    let mut config = config.clone();
    if let Some(targets) = config["targets"].as_array_mut() {
        for target in targets {
            if let Some(target) = target.as_object_mut() {
                target.remove("usage");
            }
        }
    }
    if let Some(object) = config.as_object_mut() {
        object.remove("wled");
        object.remove("layout");
    }
    config
}

/// Puts the saved settings back, importing the export if anything differs; the final `restore` is still owed.
pub(crate) fn put_back(board: &Board, id: &str) -> Res<()> {
    board.revert()?;
    if settings_only(&board.config()?) != settings_only(&read(id, "config")?) {
        board.post_ok("/api/import", &read(id, "export")?)?;
    }
    Ok(())
}

/// Puts the saved settings back and checks they are what they were. The passwords are not in the export, and the
/// relay keeps the ones it has.
pub(crate) fn restore(board: &Board, id: &str) -> Res<()> {
    put_back(board, id)?;
    let want = settings_only(&read(id, "config")?);
    let got = settings_only(&board.config()?);
    if got != want {
        return Err(format!(
            "the settings differ after restoring; the copy is in {}\nwanted {want}\ngot    {got}",
            folder().display()
        )
        .into());
    }
    std::fs::remove_file(path(id, "restore-owed"))?;
    Ok(())
}

/// The end of a run: the settings go back, and a mismatch is a failed check.
pub(crate) fn finish(context: &mut Context) -> Res<()> {
    context.sync_box.silence();
    let id = context.board.status()?["id"].as_str().unwrap_or_default().to_owned();
    match restore(&context.board, &id) {
        Ok(()) => context
            .report
            .check(32, "the board's settings are back as before", true, ""),
        Err(error) => context
            .report
            .check(32, "the board's settings are back as before", false, error),
    }
    Ok(())
}
