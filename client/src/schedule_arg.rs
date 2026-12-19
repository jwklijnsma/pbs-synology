//! `--schedule` syntax: `daily@02:00`, `weekly@03:30:mon,thu`, `every@6` (hours), `off`.

use anyhow::{Result, bail};

use agent_common::schedule::{Schedule, ScheduleKind, parse_weekday};

pub fn parse(text: &str) -> Result<Schedule> {
    let mut s = Schedule::default();
    let t = text.trim().to_lowercase();
    if t == "off" || t == "none" {
        s.enabled = false;
        return Ok(s);
    }
    let (kind, rest) = t.split_once('@').unwrap_or((t.as_str(), ""));
    s.enabled = true;
    match kind {
        "daily" => {
            s.kind = ScheduleKind::Daily;
            if !rest.is_empty() {
                s.time = check_time(rest)?;
            }
        }
        "weekly" => {
            s.kind = ScheduleKind::Weekly;
            let (time, days) = rest.split_once(':').map(|_| split_time_days(rest)).unwrap_or((rest, ""));
            if !time.is_empty() {
                s.time = check_time(time)?;
            }
            if !days.is_empty() {
                let list: Vec<String> = days.split(',').map(|d| d.trim().to_string()).collect();
                for d in &list {
                    if parse_weekday(d).is_none() {
                        bail!("unknown weekday '{d}' (use mon,tue,wed,thu,fri,sat,sun)");
                    }
                }
                s.days = list;
            }
        }
        "every" | "interval" => {
            s.kind = ScheduleKind::Interval;
            s.interval_hours = rest.trim_end_matches('h').parse().map_err(|_| anyhow::anyhow!("every@N needs a number of hours"))?;
            if !(1..=168).contains(&s.interval_hours) {
                bail!("hours between backups must be 1-168");
            }
        }
        _ => bail!("schedule must look like daily@02:00, weekly@03:30:mon,thu, every@6 or off"),
    }
    Ok(s)
}

/// `03:30:mon,thu` -> (`03:30`, `mon,thu`)
fn split_time_days(rest: &str) -> (&str, &str) {
    match rest.match_indices(':').nth(1) {
        Some((i, _)) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    }
}

fn check_time(t: &str) -> Result<String> {
    let ok = t.len() == 5
        && t.as_bytes()[2] == b':'
        && t[..2].parse::<u32>().map(|h| h < 24).unwrap_or(false)
        && t[3..].parse::<u32>().map(|m| m < 60).unwrap_or(false);
    if !ok {
        bail!("time must be HH:MM (24 hours), got '{t}'");
    }
    Ok(t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_forms() {
        let s = parse("daily@04:15").unwrap();
        assert_eq!((s.kind, s.time.as_str(), s.enabled), (ScheduleKind::Daily, "04:15", true));
        let s = parse("weekly@03:30:mon,thu").unwrap();
        assert_eq!((s.kind, s.time.as_str(), s.days.clone()), (ScheduleKind::Weekly, "03:30", vec!["mon".to_string(), "thu".to_string()]));
        let s = parse("every@6").unwrap();
        assert_eq!((s.kind, s.interval_hours), (ScheduleKind::Interval, 6));
        assert!(!parse("off").unwrap().enabled);
        assert!(parse("daily@25:00").is_err());
        assert!(parse("weekly@03:00:funday").is_err());
        assert!(parse("every@0").is_err());
        assert!(parse("sometimes").is_err());
    }
}
