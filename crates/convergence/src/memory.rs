//! Memory left on the computer: how many web apps can stay open at once.

use std::fs;

/// What a web app needs to open comfortably, in MiB.
pub const WEB_APP: u64 = 700;
/// What a native app needs (Steam, Kodi…).
pub const NATIVE_APP: u64 = 1000;
/// Below this, the app in front suffers: background apps are closed.
pub const LOW: u64 = 300;

/// Memory programs can still take without swapping, in MiB.
pub fn available() -> Option<u64> {
    parse_available(&fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_available(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|kb| kb / 1024)
}

/// Memory closing process group `pgid` would free, in MiB: what its
/// processes don't share.
pub fn used_by(pgid: i32) -> u64 {
    let Ok(dir) = fs::read_dir("/proc") else { return 0 };
    let pages: u64 = dir
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| crate::wmclose::process_group(*pid) == Some(pgid))
        .filter_map(|pid| parse_statm(&fs::read_to_string(format!("/proc/{pid}/statm")).ok()?))
        .sum();
    pages * 4 / 1024
}

/// "size resident shared …" → resident pages that aren't shared.
fn parse_statm(statm: &str) -> Option<u64> {
    let mut fields = statm.split_whitespace().skip(1).map(|f| f.parse::<u64>().ok());
    let (resident, shared) = (fields.next()??, fields.next()??);
    Some(resident.saturating_sub(shared))
}

/// How many apps to close, the first ones of `sizes` (what each would free)
/// first, to have `need` available.
pub fn to_close(available: u64, need: u64, sizes: &[u64]) -> usize {
    let mut free = available;
    sizes
        .iter()
        .take_while(|size| {
            let short = free < need;
            free += **size;
            short
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_files() {
        let meminfo = "MemTotal:        3900000 kB\nMemFree:          293000 kB\nMemAvailable:    2097152 kB\n";
        assert_eq!(parse_available(meminfo), Some(2048));
        assert_eq!(parse_available("MemTotal: 1 kB\n"), None);
        assert_eq!(parse_statm("5000 1000 300 10 0 900 0\n"), Some(700));
        assert_eq!(parse_statm(""), None);
        assert!(available().is_some_and(|m| m > 0));
    }

    #[test]
    fn closes_no_more_than_needed() {
        assert_eq!(to_close(1000, 700, &[500, 400]), 0, "enough already");
        assert_eq!(to_close(600, 700, &[500, 400]), 1);
        assert_eq!(to_close(100, 700, &[300, 400, 400]), 2);
        assert_eq!(to_close(100, 700, &[200]), 1, "all there is");
        assert_eq!(to_close(100, 700, &[]), 0);
    }
}
