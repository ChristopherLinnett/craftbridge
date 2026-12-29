//! A moment as this program writes it down for a later run, or a person, to read: one shape wherever it does.

/// The whole second `at` falls in, written the way `simctl list --json` writes `lastBootedAt`: seconds
/// since the epoch, UTC, as `2026-12-05T06:32:54Z` — the shape `simctl`'s own listing on a real machine
/// shows for every booted device, whole seconds and nothing finer. A run's clock and a `lastBootedAt`
/// read alike against each other only through this shape (`crate::simulator`): the finest thing any look can
/// tell is the whole second a boot was recorded in.
pub(crate) fn recorded_second(at: std::time::SystemTime) -> String {
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (days, second) = (since.as_secs() as i64 / 86_400, since.as_secs() % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60)
}

/// The civil date of `days`, days counted from the epoch, by Howard Hinnant's algorithm: the 400-year
/// era first, then the year within the era, then the shifted month on which the algorithm's March-based
/// calendar makes every month the same shape. Proleptic Gregorian, and it answers every day the epoch
/// seconds of a `SystemTime` can count.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468; // the algorithm's count from its own epoch of 1 March 0000, not the Unix one
    let era = (if shifted >= 0 { shifted } else { shifted - 146_096 }) / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_shift = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_shift + 2) / 5 + 1) as u32;
    let month = if month_shift < 10 { month_shift + 3 } else { month_shift - 9 };
    (if month <= 2 { year + 1 } else { year }, month as u32, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    /// A moment reads as the date and the second it falls in: checked against dated epochs, a leap day and the
    /// example of a real machine's listing.
    #[test]
    fn a_moment_is_written_as_its_date_and_second() {
        let at = |secs: u64| recorded_second(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z", "the leap day the algorithm must not skip");
        assert_eq!(at(1_796_452_374), "2026-12-05T06:32:54Z", "a second as its own machine's listing wrote one");
    }
}
