//! Downloads that do not sit on a bad connection.
//!
//! A connection can be slow for its whole life while the next one, to the
//! same server, is fine: networks spread connections over parallel links, and
//! a faulty link makes a fixed share of them crawl. Waiting it out can take
//! minutes; a new connection usually lands somewhere else. So the first
//! attempts give up as soon as a transfer stays below a speed any healthy
//! link exceeds, and only the last one is patient, for the sake of lines that
//! really are that slow.

use crate::sys::{Output, Sys};

/// Quick attempts give up when a transfer stays under this many bytes a
/// second for `QUICK_SECS`.
const QUICK_FLOOR: &str = "100000";
const QUICK_SECS: &str = "6";
const QUICK_ATTEMPTS: u32 = 3;
/// The patient attempt only gives up on a transfer that has all but stopped.
const PATIENT_FLOOR: &str = "1024";
const PATIENT_SECS: &str = "30";

/// Whether a failed curl run is worth repeating on a new connection: name
/// lookup, connecting, a transfer that stalled, was too slow or broke off.
/// An answer from the server (404, too large, a bad certificate) is final.
pub fn worth_retrying(code: Option<i32>) -> bool {
    matches!(code, Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56 | 92))
}

/// The speed rule for attempt `n` (from 1): `(floor in bytes/s, seconds)`.
fn speed_rule(attempt: u32) -> (&'static str, &'static str) {
    if attempt <= QUICK_ATTEMPTS { (QUICK_FLOOR, QUICK_SECS) } else { (PATIENT_FLOOR, PATIENT_SECS) }
}

pub struct Fetched {
    pub output: Output,
    /// How many connections it took.
    pub attempts: u32,
}

/// Runs `curl <args> <url>` with a speed rule, on a new connection each time,
/// until one succeeds or the patient attempt has failed too. `args` carries
/// everything else (protocols, limits, `-o FILE`). `retrying` hears about each
/// further attempt before it starts, with the reason the last one ended.
pub fn download(sys: &Sys, args: &[&str], url: &str, retrying: &mut dyn FnMut(u32, &str)) -> Fetched {
    let mut attempt = 1;
    loop {
        let (floor, secs) = speed_rule(attempt);
        let mut full: Vec<&str> = args.to_vec();
        full.extend(["--speed-limit", floor, "--speed-time", secs, "--", url]);
        let output = sys.run("curl", &full);
        if output.ok || output.skipped || attempt > QUICK_ATTEMPTS || !worth_retrying(output.code) {
            return Fetched { output, attempts: attempt };
        }
        attempt += 1;
        retrying(attempt, &output.reason());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_what_a_new_connection_can_fix() {
        assert!(worth_retrying(Some(28)), "too slow or timed out");
        assert!(worth_retrying(Some(7)) && worth_retrying(Some(56)) && worth_retrying(Some(18)));
        assert!(!worth_retrying(Some(22)), "the server said no (404 and the like)");
        assert!(!worth_retrying(Some(63)), "larger than allowed");
        assert!(!worth_retrying(Some(60)), "a certificate that does not check out");
        assert!(!worth_retrying(None));
    }

    #[test]
    fn quick_first_patient_last() {
        assert_eq!(speed_rule(1), (QUICK_FLOOR, QUICK_SECS));
        assert_eq!(speed_rule(QUICK_ATTEMPTS), (QUICK_FLOOR, QUICK_SECS));
        assert_eq!(speed_rule(QUICK_ATTEMPTS + 1), (PATIENT_FLOOR, PATIENT_SECS));
        // Dry runs never download.
        let fetched = download(&Sys::new(None, false), &["-fsSL"], "https://example.invalid/x", &mut |_, _| panic!("no retry in a dry run"));
        assert!(fetched.output.skipped && fetched.attempts == 1);
    }
}
