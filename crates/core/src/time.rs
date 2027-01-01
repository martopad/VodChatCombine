/// Parses `2026-12-31T23:25:54.758Z` or `2026-12-31T13:05:17+00:00` into Unix milliseconds.
pub fn parse_iso(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let (clock, offset_min) = if let Some(c) = rest.strip_suffix('Z') {
        (c, 0)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (c, o) = rest.split_at(at);
        let (h, mi) = o[1..].split_once(':')?;
        let mins = h.parse::<i64>().ok()? * 60 + mi.parse::<i64>().ok()?;
        (c, if o.starts_with('-') { -mins } else { mins })
    };
    let mut t = clock.splitn(3, ':');
    let (h, mi) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let secs = t.next()?.parse::<f64>().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970-01-01 in the proleptic Gregorian calendar.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some((days * 1440 + h * 60 + mi - offset_min) * 60_000 + (secs * 1000.).round() as i64)
}

/// `1:02:03` style, for display.
pub fn hms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_formats() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2026-12-31T23:25:54.758Z"), Some(1_798_759_554_758));
        assert_eq!(parse_iso("2024-02-29T12:00:00+00:00"), Some(1_709_208_000_000));
        assert_eq!(parse_iso("2024-02-29T12:00:00+02:00"), parse_iso("2024-02-29T10:00:00Z"));
        assert_eq!(parse_iso("nonsense"), None);
    }

    #[test]
    fn formats() {
        assert_eq!(hms(3_723_000), "1:02:03");
        assert_eq!(hms(63_000), "1:03");
    }
}
