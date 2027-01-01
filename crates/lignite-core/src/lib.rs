//! Lignite core: the router's configuration model, its validation rules, and
//! the generators that turn it into configuration for nftables,
//! systemd-networkd, dnsmasq, Unbound, Samba and Suricata.
//!
//! This crate does no I/O, so everything in it can be tested anywhere.

pub mod config;
pub mod ddns;
pub mod net;
pub mod nft;
pub mod platform;
pub mod plugin;
pub mod render;
pub mod sshkey;
pub mod validate;
pub mod wifi;

pub use config::Config;
pub use platform::Platform;
pub use plugin::Resolved;
pub use render::{render, Runtime};
pub use validate::{has_errors, validate, Issue, Severity};
