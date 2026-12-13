//! Console authentication: one administrator password (Argon2id hash on disk)
//! and in-memory sessions that end when the daemon restarts.

use crate::sys::{now, Sys};
use anyhow::{anyhow, Result};
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rand::RngCore;
use std::collections::HashMap;
use std::net::IpAddr;

pub const HASH_PATH: &str = "/etc/lignite/admin.hash";
pub const COOKIE: &str = "lignite_session";
pub const SESSION_SECS: u64 = 12 * 3600;
const MAX_FAILURES: u32 = 5;
const LOCKOUT_SECS: u64 = 300;

pub fn set_password(sys: &Sys, password: &str) -> Result<()> {
    if password.chars().count() < 10 {
        return Err(anyhow!("the password must be at least 10 characters long"));
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("hashing failed: {e}"))?.to_string();
    sys.write(HASH_PATH, &format!("{hash}\n"), 0o600)?;
    Ok(())
}

pub fn password_is_set(sys: &Sys) -> bool {
    sys.read(HASH_PATH).is_some_and(|h| !h.trim().is_empty())
}

pub fn verify(sys: &Sys, password: &str) -> bool {
    let Some(stored) = sys.read(HASH_PATH) else { return false };
    PasswordHash::new(stored.trim()).is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
}

#[derive(Default)]
pub struct Sessions {
    tokens: HashMap<String, u64>,
    failures: HashMap<IpAddr, (u32, u64)>,
}

impl Sessions {
    pub fn create(&mut self) -> String {
        let t = now();
        self.tokens.retain(|_, expiry| *expiry > t);
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        self.tokens.insert(token.clone(), t + SESSION_SECS);
        token
    }

    pub fn valid(&self, token: &str) -> bool {
        self.tokens.get(token).is_some_and(|expiry| *expiry > now())
    }

    pub fn revoke(&mut self, token: &str) {
        self.tokens.remove(token);
    }

    /// Whether this address has used up its attempts for now.
    pub fn locked_out(&mut self, ip: IpAddr) -> bool {
        let t = now();
        self.failures.retain(|_, (_, until)| *until > t);
        self.failures.get(&ip).is_some_and(|(n, _)| *n >= MAX_FAILURES)
    }

    pub fn record_failure(&mut self, ip: IpAddr) {
        let entry = self.failures.entry(ip).or_insert((0, 0));
        entry.0 += 1;
        entry.1 = now() + LOCKOUT_SECS;
    }

    pub fn record_success(&mut self, ip: IpAddr) {
        self.failures.remove(&ip);
    }
}

/// Extracts the session token from a `Cookie` header value.
pub fn token_from_cookie(header: &str) -> Option<&str> {
    header.split(';').map(str::trim).find_map(|pair| pair.strip_prefix(COOKIE)?.strip_prefix('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip_and_sessions() {
        let dir = std::env::temp_dir().join(format!("lignite-auth-{}", std::process::id()));
        let sys = Sys::new(Some(dir.clone()), false);
        assert!(!password_is_set(&sys) && !verify(&sys, "anything"));
        assert!(set_password(&sys, "short").is_err());
        set_password(&sys, "correct horse battery").unwrap();
        assert!(verify(&sys, "correct horse battery") && !verify(&sys, "correct horse batterx"));
        assert!(sys.read(HASH_PATH).unwrap().starts_with("$argon2id$"));

        let mut s = Sessions::default();
        let token = s.create();
        assert_eq!(token.len(), 64);
        assert!(s.valid(&token) && !s.valid("nope"));
        assert_eq!(token_from_cookie(&format!("a=b; {COOKIE}={token}; c=d")), Some(token.as_str()));
        assert_eq!(token_from_cookie("lignite_sessionx=1"), None);
        s.revoke(&token);
        assert!(!s.valid(&token));

        let ip: IpAddr = "192.168.10.9".parse().unwrap();
        for _ in 0..MAX_FAILURES {
            assert!(!s.locked_out(ip));
            s.record_failure(ip);
        }
        assert!(s.locked_out(ip));
        s.record_success(ip);
        assert!(!s.locked_out(ip));
        let _ = std::fs::remove_dir_all(dir);
    }
}
