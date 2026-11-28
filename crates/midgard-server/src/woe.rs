//! WoE windows in real time: Euphy's controller stores day and hours in the game server's local time
//! (`gettime`), so they are resolved with the realm's `timezone` (daylight saving included).

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// The realm's time zone; unknown names fall back to UTC (logged).
pub fn zone(name: Option<&str>) -> TimeZone {
    match name {
        None => TimeZone::UTC,
        Some(n) => TimeZone::get(n).unwrap_or_else(|e| {
            tracing::warn!("time zone {n:?} unknown, using UTC: {e}");
            TimeZone::UTC
        }),
    }
}

/// The current or next window of a weekly session (`day` 0 = Sunday, hours 0–24 local time): `(start, end, now
/// inside)`. `None` for an empty window (end ≤ start).
pub fn next_window(
    now: Timestamp,
    tz: &TimeZone,
    day: u8,
    start: u8,
    end: u8,
) -> Option<(Timestamp, Timestamp, bool)> {
    if end <= start {
        return None;
    }
    let today = now.to_zoned_datetime(tz.clone()).date();
    let at = |d: Date, hour: u8| -> Option<Timestamp> {
        let (d, hour) = if hour == 24 {
            (d.checked_add(1.day()).ok()?, 0)
        } else {
            (d, hour)
        };
        d.at(hour as i8, 0, 0, 0)
            .to_zoned_datetime(tz.clone())
            .ok()
            .map(|z| z.timestamp())
    };
    for delta in 0..=7 {
        let d = today.checked_add(delta.days()).ok()?;
        if d.weekday().to_sunday_zero_offset() != day as i8 {
            continue;
        }
        let (s, e) = (at(d, start)?, at(d, end)?);
        if now < e {
            return Some((s, e, now >= s));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn windows_in_local_time_with_daylight_saving() {
        let berlin = zone(Some("Europe/Berlin"));
        // Thursday 2026-11-26 10:00 UTC: next Sunday 19–20 Berlin (winter, UTC+1) is 2026-11-29 18:00 UTC.
        let (s, e, live) = next_window(ts("2026-11-26T10:00:00Z"), &berlin, 0, 19, 20).unwrap();
        assert_eq!(
            (s, e, live),
            (
                ts("2026-11-29T18:00:00Z"),
                ts("2026-11-29T19:00:00Z"),
                false
            )
        );
        // Inside the window.
        assert!(
            next_window(ts("2026-11-29T18:30:00Z"), &berlin, 0, 19, 20)
                .unwrap()
                .2
        );
        // Just after it: a week later.
        assert_eq!(
            next_window(ts("2026-11-29T19:00:00Z"), &berlin, 0, 19, 20)
                .unwrap()
                .0,
            ts("2026-12-06T18:00:00Z")
        );
        // Summer time (UTC+2).
        assert_eq!(
            next_window(ts("2026-07-01T00:00:00Z"), &berlin, 0, 19, 20)
                .unwrap()
                .0,
            ts("2026-07-05T17:00:00Z")
        );
        // End hour 24 = midnight; unknown zone = UTC.
        let utc = zone(Some("Mars/Olympus"));
        assert_eq!(
            next_window(ts("2026-11-26T10:00:00Z"), &utc, 4, 22, 24)
                .unwrap()
                .1,
            ts("2026-11-27T00:00:00Z")
        );
        assert!(next_window(ts("2026-11-26T10:00:00Z"), &utc, 4, 20, 20).is_none());
    }
}
