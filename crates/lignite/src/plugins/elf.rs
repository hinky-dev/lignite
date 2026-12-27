//! Whether a plugin's program is something Lignite will run: a native
//! executable for this machine. Scripts and programs that need a language
//! runtime are refused, so a plugin never brings an interpreter to the router
//! and always starts quickly. This is a rule about what a plugin may be, not
//! a safety barrier: a native program runs as root like Lignite itself.

/// What was learned about a program Lignite accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elf {
    /// It needs shared libraries from the system it runs on, so it may not
    /// start on another distribution or after an upgrade.
    pub dynamic: bool,
}

const EM_X86_64: u16 = 62;
const EM_AARCH64: u16 = 183;
const PT_INTERP: u32 = 3;

/// The machine type this Lignite was built for, as ELF headers name it.
fn native_machine() -> Option<u16> {
    if cfg!(target_arch = "x86_64") {
        Some(EM_X86_64)
    } else if cfg!(target_arch = "aarch64") {
        Some(EM_AARCH64)
    } else {
        None
    }
}

fn machine_name(m: u16) -> String {
    match m {
        EM_X86_64 => "x86-64".into(),
        EM_AARCH64 => "64-bit ARM".into(),
        3 => "32-bit x86".into(),
        40 => "32-bit ARM".into(),
        243 => "RISC-V".into(),
        other => format!("machine type {other}"),
    }
}

/// Inspects the start of a file. `Err` says, as the end of a sentence
/// beginning "its program", why it will not be run.
pub fn inspect(bytes: &[u8]) -> Result<Elf, String> {
    if bytes.starts_with(b"#!") {
        return Err("is a script; a plugin's program must be a compiled native executable".into());
    }
    if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" {
        return Err("is not a native executable (ELF)".into());
    }
    // 64-bit, little-endian: the only kind the machines Lignite runs on use.
    if bytes[4] != 2 || bytes[5] != 1 {
        return Err("is not a 64-bit little-endian executable".into());
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let kind = u16_at(16);
    // 2: executable. 3: shared object, which is also what position-independent executables are.
    if kind != 2 && kind != 3 {
        return Err("is not an executable".into());
    }
    let machine = u16_at(18);
    match native_machine() {
        Some(native) if native == machine => {}
        Some(native) => return Err(format!("was built for {}, and this router is {}", machine_name(machine), machine_name(native))),
        None => return Err("cannot be checked on this kind of machine".into()),
    }
    // A program header naming an interpreter means it is dynamically linked.
    let phoff = u64::from_le_bytes(bytes[32..40].try_into().expect("eight bytes")) as usize;
    let (phentsize, phnum) = (u16_at(54) as usize, u16_at(56) as usize);
    let mut dynamic = false;
    for i in 0..phnum {
        let at = phoff.saturating_add(i.saturating_mul(phentsize));
        let Some(entry) = bytes.get(at..at.saturating_add(4)) else { break };
        if u32::from_le_bytes(entry.try_into().expect("four bytes")) == PT_INTERP {
            dynamic = true;
        }
    }
    Ok(Elf { dynamic })
}

/// How much of a file [`inspect`] needs: the header and the program headers,
/// which sit right after it.
pub const HEAD: usize = 4096;

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal header: the right magic, class, byte order, type and machine.
    fn header(machine: u16, interp: bool) -> Vec<u8> {
        let mut b = vec![0u8; 64 + 56];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[16..18].copy_from_slice(&3u16.to_le_bytes());
        b[18..20].copy_from_slice(&machine.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&1u16.to_le_bytes());
        b[64..68].copy_from_slice(&(if interp { PT_INTERP } else { 1 }).to_le_bytes());
        b
    }

    #[test]
    fn only_native_executables_are_accepted() {
        let native = native_machine().expect("tests run on a supported machine");
        assert_eq!(inspect(&header(native, false)), Ok(Elf { dynamic: false }));
        assert_eq!(inspect(&header(native, true)), Ok(Elf { dynamic: true }));
        let other = if native == EM_X86_64 { EM_AARCH64 } else { EM_X86_64 };
        assert!(inspect(&header(other, false)).unwrap_err().contains("was built for"));
        assert!(inspect(b"#!/bin/sh\necho hi\n").unwrap_err().contains("script"));
        assert!(inspect(b"#!/usr/bin/env python3\n").unwrap_err().contains("script"));
        assert!(inspect(b"PK\x03\x04 a jar or zip").unwrap_err().contains("not a native executable"));
        assert!(inspect(b"").unwrap_err().contains("not a native executable"));
        let mut thirty_two = header(native, false);
        thirty_two[4] = 1;
        assert!(inspect(&thirty_two).unwrap_err().contains("64-bit"));
        // The program running these tests is one.
        let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(inspect(&me[..HEAD.min(me.len())]).is_ok());
    }
}
