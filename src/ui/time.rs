//! Local time with zone abbreviation (default display) and UTC (tooltips).
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use std::sync::OnceLock;

pub fn tz() -> Tz {
    static TZ: OnceLock<Tz> = OnceLock::new();
    *TZ.get_or_init(|| iana_time_zone::get_timezone().ok().and_then(|n| n.parse().ok()).unwrap_or(chrono_tz::UTC))
}

/// e.g. "18:59:01 CET"
pub fn hms(t: &DateTime<Utc>) -> String {
    t.with_timezone(&tz()).format("%H:%M:%S %Z").to_string()
}

/// e.g. "Tue 18:59 CET"
pub fn day_hm(t: &DateTime<Utc>) -> String {
    let l = t.with_timezone(&tz());
    let today = Utc::now().with_timezone(&tz()).date_naive();
    if l.date_naive() == today {
        l.format("today %H:%M %Z").to_string()
    } else if l.date_naive() == today.succ_opt().unwrap_or(today) {
        l.format("tomorrow %H:%M %Z").to_string()
    } else {
        l.format("%a %d %H:%M %Z").to_string()
    }
}

/// Tooltip text with the UTC equivalent.
pub fn utc_tip(t: &DateTime<Utc>) -> String {
    format!("{} UTC", t.format("%Y-%m-%d %H:%M:%S"))
}

pub fn ago(t: &DateTime<Utc>) -> String {
    let s = (Utc::now() - *t).num_seconds().max(0);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        _ => format!("{}h{:02}m ago", s / 3600, s / 60 % 60),
    }
}

pub fn until(t: &DateTime<Utc>) -> String {
    let s = (*t - Utc::now()).num_seconds();
    if s <= 0 { return "now".into(); }
    if s < 3600 { format!("in {}m {:02}s", s / 60, s % 60) } else { format!("in {}h {:02}m", s / 3600, s / 60 % 60) }
}
