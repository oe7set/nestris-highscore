//! Wall clock and timestamp conversion (the only place that reads the time).
//!
//! The database stores times as `Millis` (ms since the Unix epoch, UTC);
//! the station's payloads use RFC 3339 strings. "Today" is the local
//! calendar day of the station PC (time zone from the OS).

use chrono::{DateTime, Local, NaiveTime, SecondsFormat, TimeZone, Utc};
use hs_core::Millis;

pub fn now_ms() -> Millis {
    Utc::now().timestamp_millis()
}

/// Parse an RFC 3339 timestamp (`2026-12-04T18:00:00.000Z`) to `Millis`.
pub fn parse_ts(s: &str) -> Option<Millis> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}

/// Format `Millis` as RFC 3339 UTC with milliseconds (what the host expects).
pub fn fmt_ts(ms: Millis) -> String {
    Utc.timestamp_millis_opt(ms)
        .single()
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// `[start, end)` of the local calendar day containing `ms`.
pub fn local_day(ms: Millis) -> (Millis, Millis) {
    local_day_in(&Local, ms)
}

fn local_day_in<Tz: TimeZone>(tz: &Tz, ms: Millis) -> (Millis, Millis) {
    let Some(t) = tz.timestamp_millis_opt(ms).single() else { return (ms, ms + 86_400_000) };
    let date = t.date_naive();
    let start_of = |d: chrono::NaiveDate| {
        // `earliest` handles a DST change at midnight.
        tz.from_local_datetime(&d.and_time(NaiveTime::MIN)).earliest().map_or(ms, |s| s.timestamp_millis())
    };
    let next = date.succ_opt().unwrap_or(date);
    (start_of(date), start_of(next))
}

/// Local `HH:MM` for lists.
pub fn local_hm(ms: Millis) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// Local `DD.MM. HH:MM` for older entries.
pub fn local_dm_hm(ms: Millis) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%d.%m. %H:%M").to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn roundtrip() {
        let ms = parse_ts("2026-12-04T18:00:00.123Z").unwrap();
        assert_eq!(ms, 1_796_407_200_123);
        assert_eq!(fmt_ts(ms), "2026-12-04T18:00:00.123Z");
        assert_eq!(parse_ts("2026-12-04T19:00:00.123+01:00"), Some(ms));
        assert_eq!(parse_ts("garbage"), None);
    }

    #[test]
    fn local_day_bounds() {
        let cet = FixedOffset::east_opt(3600).unwrap();
        // 00:30 local on Dec 5 = 23:30 UTC on Dec 4.
        let ms = parse_ts("2026-12-04T23:30:00Z").unwrap();
        let (a, b) = local_day_in(&cet, ms);
        assert_eq!(a, parse_ts("2026-12-04T23:00:00Z").unwrap());
        assert_eq!(b - a, 86_400_000);
    }
}
