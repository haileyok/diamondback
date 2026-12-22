//! Stands in for crates/backup where the store is a model: that one has no files, so there is nothing to back up. It has what settings.rt and main.rt of crates/diamondback need, and refuses to begin.
//! backups.rs beside it takes the place of the program's own.

use std::collections::BTreeSet;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::{Options, Store};

pub mod bucket {
    pub struct Place {
        pub url: String,
        pub prefix: String,
        pub region: String,
        pub access_key: String,
        pub secret_key: String,
    }
}

#[derive(Clone)]
pub enum Target {
    Folder(PathBuf),
    Bucket { egress: SocketAddr, place: Arc<bucket::Place> },
}

#[derive(Clone)]
pub struct Settings {
    pub targets: Vec<Target>,
    pub key: [u8; 32],
    pub every_ms: u64,
    pub keep_ms: u64,
    pub deletes: bool,
    pub rate: u64,
    pub let_go: BTreeSet<u32>,
}

pub struct Backup {
    is_on: bool,
}

impl Backup {
    pub fn new(settings: Option<Settings>) -> Backup {
        Backup { is_on: settings.is_some() }
    }

    pub fn is_on(&self) -> bool {
        self.is_on
    }

    pub fn open_store(&self, folder: &Path, options: Options) -> io::Result<Store> {
        Store::open(folder, &options)
    }

    pub fn close(&self, _: Duration) {}
}
