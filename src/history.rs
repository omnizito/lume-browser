//! Groups Lume's saved visits by day for the history page on both desktops.

use crate::import_data::Entry;

pub const PAGE_URL: &str = "lume://history";

/// One visit as the history page lists it.
pub struct Visit<'a> {
    pub entry: &'a Entry,
    /// Local time of the visit, such as "14:05".
    pub time: String,
}

pub struct Day<'a> {
    /// "Today", "Yesterday" or a date such as "Monday, 8 December 2026".
    pub label: String,
    pub visits: Vec<Visit<'a>>,
}

/// Visits matching `query` (title or address, ignoring case), newest first, grouped by local day.
pub fn days<'a>(entries: &'a [Entry], query: &str) -> Vec<Day<'a>> {
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    days_at(entries, query, now, utc_offset)
}

fn days_at<'a>(
    entries: &'a [Entry],
    query: &str,
    now: i64,
    offset: impl Fn(i64) -> i64,
) -> Vec<Day<'a>> {
    let query = query.trim().to_lowercase();
    let today = (now + offset(now)).div_euclid(86_400);
    let mut visits: Vec<_> = entries
        .iter()
        .filter(|entry| entry.last_visit > 0)
        .filter(|entry| {
            query.is_empty()
                || entry.name.to_lowercase().contains(&query)
                || entry.url.to_lowercase().contains(&query)
        })
        .collect();
    visits.sort_by_key(|entry| std::cmp::Reverse(entry.last_visit));
    let mut days: Vec<(i64, Day)> = Vec::new();
    for entry in visits {
        let seconds = entry.last_visit / 1_000_000;
        let local = seconds + offset(seconds);
        let day = local.div_euclid(86_400);
        let minutes = local.rem_euclid(86_400) / 60;
        let visit = Visit {
            entry,
            time: format!("{:02}:{:02}", minutes / 60, minutes % 60),
        };
        match days.last_mut() {
            Some((current, group)) if *current == day => group.visits.push(visit),
            _ => days.push((
                day,
                Day {
                    label: day_label(day, today),
                    visits: vec![visit],
                },
            )),
        }
    }
    days.into_iter().map(|(_, day)| day).collect()
}

/// "Today at 14:05", "Yesterday at 09:30" or a date with the time, for a time in microseconds.
pub fn describe_time(micros: i64) -> String {
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    let seconds = micros / 1_000_000;
    let local = seconds + utc_offset(seconds);
    let minutes = local.rem_euclid(86_400) / 60;
    let day = day_label(
        local.div_euclid(86_400),
        (now + utc_offset(now)).div_euclid(86_400),
    );
    format!("{day} at {:02}:{:02}", minutes / 60, minutes % 60)
}
fn day_label(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => {
            const WEEKDAYS: [&str; 7] = [
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
            ];
            const MONTHS: [&str; 12] = [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ];
            let (year, month, date) = civil_date(day);
            format!(
                "{}, {date} {} {year}",
                WEEKDAYS[day.rem_euclid(7) as usize],
                MONTHS[month as usize - 1]
            )
        }
    }
}

/// Year, month and day for a count of days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Seconds to add to a UTC time to get the local time at that moment.
#[cfg(windows)]
fn utc_offset(seconds: i64) -> i64 {
    use windows_sys::Win32::{Foundation::FILETIME, Storage::FileSystem::FileTimeToLocalFileTime};
    let ticks = (seconds + 11_644_473_600) as u64 * 10_000_000;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } == 0 {
        return 0;
    }
    let local = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
    (local as i64 - ticks as i64) / 10_000_000
}

#[cfg(target_os = "linux")]
fn utc_offset(seconds: i64) -> i64 {
    gtk::glib::DateTime::from_unix_local(seconds).map_or(0, |time| time.utc_offset().as_seconds())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(name: &str, url: &str, seconds: i64) -> Entry {
        Entry {
            name: name.into(),
            url: url.into(),
            folder: String::new(),
            last_visit: seconds * 1_000_000,
            visit_count: 1,
        }
    }

    #[test]
    fn groups_by_local_day_and_filters() {
        // 2026-12-11 12:00 UTC is a Friday.
        let now = 1_796_990_400;
        let entries = [
            visit("Rust", "https://www.rust-lang.org/", now - 60),
            visit("News", "https://news.example/", now - 86_400),
            visit("Old", "https://old.example/", now - 3 * 86_400),
        ];
        let days = days_at(&entries, "", now, |_| 0);
        let labels: Vec<_> = days.iter().map(|day| day.label.as_str()).collect();
        assert_eq!(labels, ["Today", "Yesterday", "Tuesday, 8 December 2026"]);
        assert_eq!(days[0].visits[0].time, "11:59");
        let found = days_at(&entries, "NEWS", now, |_| 0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].visits[0].entry.name, "News");
        // A two-hour offset moves 23:00 UTC into the next local day.
        let late = [visit("Late", "https://late.example/", now - 13 * 3_600)];
        assert_eq!(days_at(&late, "", now, |_| 0)[0].label, "Yesterday");
        let shifted = days_at(&late, "", now, |_| 7_200);
        assert_eq!(
            (
                shifted[0].label.as_str(),
                shifted[0].visits[0].time.as_str()
            ),
            ("Today", "01:00")
        );
    }
}
