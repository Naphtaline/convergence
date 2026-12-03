//! Local wall-clock time without a date/time crate.

use std::sync::Once;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::sys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub hour: u8,
    pub minute: u8,
    /// 0 = Sunday
    pub weekday: u8,
    pub day: u8,
    /// 1..=12
    pub month: u8,
}

static TZ: Once = Once::new();

pub fn now() -> LocalTime {
    TZ.call_once(|| unsafe { sys::tzset() });
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let t = secs as sys::time_t;
    let mut tm = sys::tm::default();
    let ok = unsafe { !sys::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        let s = secs % 86_400;
        return LocalTime { hour: (s / 3600) as u8, minute: (s / 60 % 60) as u8, weekday: 0, day: 1, month: 1 };
    }
    LocalTime {
        hour: tm.tm_hour as u8,
        minute: tm.tm_min as u8,
        weekday: tm.tm_wday as u8,
        day: tm.tm_mday as u8,
        month: (tm.tm_mon + 1) as u8,
    }
}

impl LocalTime {
    /// "19:42"
    pub fn hhmm(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// "jeudi 3 décembre"
    pub fn french_date(&self) -> String {
        const DAYS: [&str; 7] = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
        const MONTHS: [&str; 12] = [
            "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre",
            "octobre", "novembre", "décembre",
        ];
        format!(
            "{} {} {}",
            DAYS[(self.weekday % 7) as usize],
            self.day,
            MONTHS[(self.month.clamp(1, 12) - 1) as usize]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let t = LocalTime { hour: 9, minute: 5, weekday: 4, day: 3, month: 12 };
        assert_eq!(t.hhmm(), "09:05");
        assert_eq!(t.french_date(), "jeudi 3 décembre");
    }

    #[test]
    fn now_is_sane() {
        let t = now();
        assert!(t.hour < 24 && t.minute < 60 && (1..=12).contains(&t.month));
    }
}
