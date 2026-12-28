//! ZIP stores DOS local wall time. 7-Zip likewise reports local time in its
//! technical listing. TAR stores whole UTC seconds.
use std::time::SystemTime;
use time::{Date, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};
fn utc(local: PrimitiveDateTime) -> i64 {
    let guess = local.assume_utc();
    let offset = UtcOffset::local_offset_at(guess).unwrap_or(UtcOffset::UTC);
    (local.assume_offset(offset).unix_timestamp_nanos() / 1_000_000) as i64
}
pub fn from_zip(date: zip::DateTime) -> Option<i64> {
    let calendar = Date::from_calendar_date(
        date.year() as i32,
        date.month().try_into().ok()?,
        date.day(),
    )
    .ok()?;
    let clock = Time::from_hms(date.hour(), date.minute(), date.second()).ok()?;
    Some(utc(PrimitiveDateTime::new(calendar, clock)))
}
pub fn from_seven(raw: &str) -> Option<i64> {
    let fmt = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    PrimitiveDateTime::parse(raw.get(..19)?, fmt).ok().map(utc)
}
pub fn to_zip(stamp: SystemTime) -> Option<zip::DateTime> {
    let date = OffsetDateTime::from(stamp);
    let local = date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(UtcOffset::UTC));
    zip::DateTime::from_date_and_time(
        local.year().try_into().ok()?,
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute(),
        local.second(),
    )
    .ok()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seven_and_zip_use_consistent_local_dates() {
        let stamp = zip::DateTime::from_date_and_time(2026, 1, 6, 19, 0, 12).unwrap();
        assert_eq!(from_zip(stamp), from_seven("2026-01-06 19:00:12.0000000"));
        assert_eq!(from_seven("not a timestamp"), None);
        assert!(from_zip(stamp).is_some());
    }
}
