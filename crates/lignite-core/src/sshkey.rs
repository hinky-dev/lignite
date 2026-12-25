//! SSH public keys, as pasted from a `.pub` file.
//!
//! A line of `authorized_keys` can carry far more than a key: options before
//! it run a command, forward ports or set the environment for whoever logs in
//! with it. So what is pasted is never copied through. It is taken apart,
//! checked against what the key itself says it is, and written back out from
//! the parts: a key type, the key, and a label made of harmless characters.

use base64::Engine;

/// The kinds of key accepted: what current OpenSSH generates. No DSA, no
/// certificates.
const KINDS: &[&str] = &[
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];
/// RSA keys shorter than this are refused.
const MIN_RSA_BITS: u32 = 2048;
/// Longer than any real public key (an 8192-bit RSA key is about 1,400).
const MAX_BLOB_CHARS: usize = 2800;

#[derive(Debug, Clone, PartialEq)]
pub struct PublicKey {
    /// `ssh-ed25519`, `ssh-rsa`, …
    pub kind: String,
    /// The key itself, base64 as in the `.pub` file.
    pub blob: String,
    /// The comment that followed the key, if any. Never written anywhere
    /// unchecked; offered as a default label only.
    pub comment: String,
    /// Key length for RSA.
    pub bits: Option<u32>,
}

impl PublicKey {
    /// `<kind> <blob>`: how a key is stored in the configuration.
    pub fn canonical(&self) -> String {
        format!("{} {}", self.kind, self.blob)
    }
}

/// Reads one big-endian length-prefixed string from the front of `data`.
fn take<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let rest = data.get(4..)?;
    let (head, tail) = (rest.get(..len)?, rest.get(len..)?);
    *data = tail;
    Some(head)
}

/// Takes a pasted public key apart. The error says what to do instead, in
/// words for the person who pasted it.
pub fn parse(text: &str) -> Result<PublicKey, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Paste the public key: one line starting with ssh-ed25519, ssh-rsa or ecdsa-sha2-….".into());
    }
    if text.contains("PRIVATE KEY") {
        return Err("That is a private key. It must never leave your computer: paste the public key instead, the contents of the file ending in .pub.".into());
    }
    if text.lines().count() > 1 {
        return Err("Paste a single key on one line. For several keys, add them one at a time.".into());
    }
    let mut parts = text.split_ascii_whitespace();
    let (kind, blob) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if !KINDS.contains(&kind) {
        return Err(if kind.contains("-cert-") {
            "SSH certificates are not supported; paste the plain public key.".into()
        } else if kind == "ssh-dss" {
            "DSA keys are no longer accepted by SSH servers. Create a new key with `ssh-keygen -t ed25519`.".into()
        } else {
            "The line must start with the key type (ssh-ed25519, ssh-rsa or ecdsa-sha2-…), followed by the key. Nothing may come before the key type.".into()
        });
    }
    if blob.is_empty() || blob.len() > MAX_BLOB_CHARS {
        return Err("The key after the key type is missing or far too long. Copy the whole line from the .pub file.".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(blob).map_err(|_| "The key is damaged or cut short. Copy the whole line from the .pub file again.".to_string())?;
    // The key names its own type inside; a pasted line whose two halves
    // disagree is not a key anyone generated.
    let mut data = bytes.as_slice();
    if take(&mut data) != Some(kind.as_bytes()) {
        return Err("The key does not match its key type. Copy the whole line from the .pub file again.".into());
    }
    let mut bits = None;
    match kind {
        "ssh-rsa" => {
            let (Some(_exponent), Some(modulus)) = (take(&mut data), take(&mut data)) else {
                return Err("The key is damaged or cut short. Copy the whole line from the .pub file again.".into());
            };
            let modulus: Vec<u8> = modulus.iter().copied().skip_while(|b| *b == 0).collect();
            let length = modulus.first().map(|first| modulus.len() as u32 * 8 - first.leading_zeros()).unwrap_or(0);
            if length < MIN_RSA_BITS {
                return Err(format!("This RSA key is only {length} bits long, which is too weak. Create a new key with `ssh-keygen -t ed25519`."));
            }
            bits = Some(length);
        }
        "ssh-ed25519" => {
            if take(&mut data).map(<[u8]>::len) != Some(32) {
                return Err("The key is damaged or cut short. Copy the whole line from the .pub file again.".into());
            }
        }
        _ => {
            if take(&mut data).is_none() {
                return Err("The key is damaged or cut short. Copy the whole line from the .pub file again.".into());
            }
        }
    }
    Ok(PublicKey { kind: kind.to_string(), blob: blob.to_string(), comment: parts.collect::<Vec<_>>().join(" "), bits })
}

/// An account name as Linux has them: no group marks, no path characters.
pub fn valid_account(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_lowercase() || b == b'_') && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keys made for these tests with ssh-keygen; nothing uses them.
    pub const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILPrIfLL0MPyXc3Ly8WiE3Ny+7kQgur0l1VbQ0RYWRr3";

    fn blob(parts: &[&[u8]]) -> String {
        let mut bytes = vec![];
        for p in parts {
            bytes.extend((p.len() as u32).to_be_bytes());
            bytes.extend(*p);
        }
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn takes_a_key_apart() {
        let key = parse(&format!("  {ED25519} me@laptop  \n")).unwrap();
        assert_eq!((key.kind.as_str(), key.comment.as_str(), key.bits), ("ssh-ed25519", "me@laptop", None));
        assert_eq!(key.canonical(), ED25519);
        // A comment may hold spaces; it is kept apart from the key.
        assert_eq!(parse(&format!("{ED25519} work laptop, 2026")).unwrap().comment, "work laptop, 2026");
        // RSA reports its length, from the key itself.
        let mut modulus = vec![0u8];
        modulus.extend([0x80u8].iter().chain([0u8; 255].iter()));
        let rsa = format!("ssh-rsa {}", blob(&[b"ssh-rsa", &[1, 0, 1], &modulus]));
        assert_eq!(parse(&rsa).unwrap().bits, Some(2048));
        // Other kinds only need to be what they say they are.
        let ecdsa = format!("ecdsa-sha2-nistp256 {}", blob(&[b"ecdsa-sha2-nistp256", b"nistp256", &[4u8; 65]]));
        assert!(parse(&ecdsa).is_ok());
    }

    #[test]
    fn refuses_what_is_not_just_a_key() {
        let says = |text: &str, needle: &str| {
            let e = parse(text).expect_err(text);
            assert!(e.contains(needle), "{text:?} gave {e:?}, wanted {needle:?}");
        };
        // Anything before the key type would be options: a command to run, ports to forward.
        says(&format!("command=\"/bin/sh\" {ED25519}"), "Nothing may come before the key type");
        says(&format!("no-pty,permitopen=\"10.0.0.1:22\" {ED25519}"), "Nothing may come before");
        says(&format!("environment=\"A=b\" {ED25519}"), "Nothing may come before");
        // A second line would be a second entry in the file.
        says(&format!("{ED25519}\ncommand=\"x\" {ED25519}"), "single key on one line");
        says(&format!("{ED25519}\r\n{ED25519}"), "single key on one line");
        // The private half must never be pasted.
        says("-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----", "private key");
        says("-----BEGIN RSA PRIVATE KEY-----", "private key");
        // Damaged, mismatched, weak, obsolete, unsupported.
        says("ssh-ed25519", "missing or far too long");
        says(&ED25519[..ED25519.len() - 4], "damaged or cut short");
        says(&ED25519[..ED25519.len() - 3], "damaged or cut short");
        says("ssh-ed25519 not*base64", "damaged or cut short");
        says(&format!("ssh-rsa {}", &ED25519[12..]), "does not match its key type");
        says(&format!("ssh-ed25519 {}", blob(&[b"ssh-ed25519", &[1u8; 31]])), "damaged or cut short");
        let mut small = vec![0x80u8];
        small.extend([0u8; 127]);
        says(&format!("ssh-rsa {}", blob(&[b"ssh-rsa", &[1, 0, 1], &small])), "only 1024 bits");
        says("ssh-dss AAAAB3NzaC1kc3MAAACB", "DSA keys are no longer accepted");
        says("ssh-ed25519-cert-v01@openssh.com AAAA", "certificates are not supported");
        says("", "Paste the public key");
        says(&format!("ssh-ed25519 {}", "A".repeat(3000)), "missing or far too long");
    }

    #[test]
    fn account_names() {
        for good in ["ekeyser", "root", "_svc", "build-1", "a"] {
            assert!(valid_account(good), "{good}");
        }
        for bad in ["", "@wheel", "../etc", "Root", "a b", "a/b", "1abc", "name.with.dot", &"x".repeat(33)] {
            assert!(!valid_account(bad), "{bad}");
        }
    }
}
