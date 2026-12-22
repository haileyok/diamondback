//! What crates/diamondback/src/backups.rt is where the store is a model: see lib.rs.

use backup::Backup;
use json::Json;
use server::{Backups, Config};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use store::Store;

pub fn begin_restored(_: &Option<backup::Settings>, _: &Path) -> Result<(), String> {
    Ok(())
}

pub fn begin(backup: &Backup, _: &Store, _: &Path, _: &Config) -> Result<(), String> {
    if backup.is_on() { Err("the store is a model, and has no backup".to_string()) } else { Ok(()) }
}

pub fn reporter(_: Arc<Backup>) -> Backups {
    Arc::new(|| Json::Array(Vec::new()))
}

pub fn command(_: &[String]) -> Result<ExitCode, String> {
    Err("the store is a model, and has no backup".to_string())
}
