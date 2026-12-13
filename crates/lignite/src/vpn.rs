//! WireGuard key handling and live tunnel status. The tunnels themselves are
//! created by systemd-networkd from the generated `.netdev` files.

use crate::sys::Sys;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use lignite_core::config::Config;
use lignite_core::render::WG_KEY_DIR;
use rand::RngCore;
use serde::Serialize;
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keypair {
    pub private_key: String,
    pub public_key: String,
}

pub fn keypair() -> Keypair {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let secret = StaticSecret::from(bytes);
    let public = PublicKey::from(&secret);
    Keypair { private_key: B64.encode(secret.to_bytes()), public_key: B64.encode(public.as_bytes()) }
}

fn key_path(interface: &str) -> String {
    format!("{WG_KEY_DIR}/{interface}.key")
}

/// Creates the private key of any tunnel that does not have one yet.
pub fn ensure_keys(sys: &Sys, cfg: &Config, note: &mut dyn FnMut(String)) {
    if cfg.vpn.wireguard.is_empty() {
        return;
    }
    let _ = sys.mkdir(WG_KEY_DIR, 0o750);
    let _ = sys.run("chgrp", &["systemd-network", &sys.path(WG_KEY_DIR).to_string_lossy()]);
    for t in &cfg.vpn.wireguard {
        let path = key_path(&t.interface);
        if !sys.exists(&path) {
            match sys.write(&path, &format!("{}\n", keypair().private_key), 0o640) {
                Ok(_) => note(format!("generated a private key for {}", t.interface)),
                Err(e) => note(format!("could not write {path}: {e}")),
            }
        }
        let _ = sys.run("chgrp", &["systemd-network", &sys.path(&path).to_string_lossy()]);
    }
}

/// Public key of a tunnel, derived from its stored private key.
pub fn public_key(sys: &Sys, interface: &str) -> Option<String> {
    let text = sys.read(&key_path(interface))?;
    let bytes: [u8; 32] = B64.decode(text.trim()).ok()?.try_into().ok()?;
    Some(B64.encode(PublicKey::from(&StaticSecret::from(bytes)).as_bytes()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub name: String,
    pub interface: String,
    pub public_key: Option<String>,
    pub listen_port: u16,
    pub peers: Vec<Peer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub public_key: String,
    pub endpoint: Option<String>,
    /// Unix seconds; 0 when the peer has never connected.
    pub latest_handshake: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

pub fn status(sys: &Sys, cfg: &Config) -> Vec<Tunnel> {
    cfg.vpn
        .wireguard
        .iter()
        .map(|t| {
            // `wg show <if> dump`: first line is the interface, then one line per peer:
            // public-key, preshared-key, endpoint, allowed-ips, latest-handshake, rx, tx, keepalive
            let out = sys.run("wg", &["show", &t.interface, "dump"]);
            let peers = out
                .stdout
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let f: Vec<&str> = line.split('\t').collect();
                    (f.len() >= 7).then(|| Peer {
                        public_key: f[0].to_string(),
                        endpoint: Some(f[2].to_string()).filter(|e| e != "(none)"),
                        latest_handshake: f[4].parse().unwrap_or(0),
                        rx_bytes: f[5].parse().unwrap_or(0),
                        tx_bytes: f[6].parse().unwrap_or(0),
                    })
                })
                .collect();
            Tunnel { name: t.name.clone(), interface: t.interface.clone(), public_key: public_key(sys, &t.interface), listen_port: t.listen_port, peers }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_valid_and_derivable() {
        let k = keypair();
        assert!(lignite_core::net::valid_wg_key(&k.private_key) && lignite_core::net::valid_wg_key(&k.public_key));
        // RFC 7748 §6.1 test vector: Alice's private and public keys.
        let private = hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let public = hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let derived = PublicKey::from(&StaticSecret::from(<[u8; 32]>::try_from(private).unwrap()));
        assert_eq!(derived.as_bytes().as_slice(), public.as_slice());
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
