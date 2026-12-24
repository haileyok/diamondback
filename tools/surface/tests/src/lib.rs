//! What the handlers do, without a socket. `world` has the server and everybody whom it asks.

#![cfg(test)]

mod accounts;
mod blobs;
mod expected;
mod hose;
mod large_blobs;
mod moving;
mod next_file;
mod oauth;
mod pay;
mod points;
mod records;
pub mod requests;
mod rescue;
mod runs;
mod sequences;
mod spaces;
mod sync;
mod trees;
mod waiting;
mod world;
mod yubikeys;
