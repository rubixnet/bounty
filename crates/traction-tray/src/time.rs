//! "Paused until HH:MM" in the user's local time.
//!
//! The formatter is pure (it takes the offset); [`local_utc_offset_secs`]
//! asks the OS. When the OS cannot say, the caller passes `None` and the
//! time is shown in UTC and labelled, never silently wrong.

/// `HH:MM` for Unix milliseconds at `utc_offset_secs` (east positive), or
/// `HH:MM UTC` when the offset is unknown.
pub fn format_hhmm(ms: i64, utc_offset_secs: Option<i32>) -> String {
    let local = ms.div_euclid(1000) + i64::from(utc_offset_secs.unwrap_or(0));
    let minute_of_day = local.rem_euclid(86_400) / 60;
    let text = format!("{:02}:{:02}", minute_of_day / 60, minute_of_day % 60);
    if utc_offset_secs.is_some() {
        text
    } else {
        format!("{text} UTC")
    }
}

/// The local UTC offset in effect at `ms`, or `None` when the OS cannot say.
pub fn local_utc_offset_secs(ms: i64) -> Option<i32> {
    os_offset(ms.div_euclid(1000))
}

#[cfg(unix)]
fn os_offset(unix_secs: i64) -> Option<i32> {
    // `time_t` is 32-bit on some targets, so the conversion can really fail.
    #[allow(clippy::useless_conversion)]
    let secs: libc::time_t = unix_secs.try_into().ok()?;
    // SAFETY: `tm` is plain data; `localtime_r` writes it and reads only
    // `secs`. A null return means the conversion failed.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::localtime_r(&secs, &mut tm) };
    if ok.is_null() {
        return None;
    }
    i32::try_from(tm.tm_gmtoff).ok()
}

#[cfg(windows)]
fn os_offset(unix_secs: i64) -> Option<i32> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // 100 ns ticks from 1601-01-01.
    let ticks = u64::try_from(unix_secs.checked_add(11_644_473_600)?)
        .ok()?
        .checked_mul(10_000_000)?;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc_st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local_st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers to plain data; null time zone = the current one.
    let ok = unsafe {
        FileTimeToSystemTime(&utc, &mut utc_st) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) != 0
    };
    if !ok {
        return None;
    }
    let secs = |st: &SYSTEMTIME| {
        i32::from(st.wHour) * 3600 + i32::from(st.wMinute) * 60 + i32::from(st.wSecond)
    };
    // The difference of the two wall clocks, folded into (-12h, +14h].
    let mut diff = secs(&local_st) - secs(&utc_st);
    if diff > 14 * 3600 {
        diff -= 86_400;
    } else if diff <= -12 * 3600 {
        diff += 86_400;
    }
    Some(diff)
}

#[cfg(not(any(unix, windows)))]
fn os_offset(_unix_secs: i64) -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-05 12:34:56 UTC.
    const MS: i64 = 1_796_474_096_000;

    #[test]
    fn utc_is_labelled_when_the_offset_is_unknown() {
        assert_eq!(format_hhmm(MS, None), "12:34 UTC");
    }

    #[test]
    fn offsets_shift_and_wrap_the_day() {
        assert_eq!(format_hhmm(MS, Some(0)), "12:34");
        assert_eq!(format_hhmm(MS, Some(3600)), "13:34");
        assert_eq!(format_hhmm(MS, Some(-5 * 3600)), "07:34");
        assert_eq!(format_hhmm(MS, Some(5 * 3600 + 1800)), "18:04");
        assert_eq!(format_hhmm(MS, Some(12 * 3600)), "00:34");
        assert_eq!(format_hhmm(0, Some(-3600)), "23:00");
        assert_eq!(format_hhmm(-1, None), "23:59 UTC");
    }

    #[test]
    fn the_os_offset_is_sane_when_it_answers() {
        if let Some(offset) = local_utc_offset_secs(MS) {
            assert!((-14 * 3600..=14 * 3600).contains(&offset), "{offset}");
        }
    }
}
