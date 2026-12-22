//! Periods: presets, the comparison period and the date strings the data section takes (`YYYY-MM-DD`, inclusive).
use chrono::{Datelike, Duration, NaiveDate};

pub const GRAINS: [&str; 4] = ["hour", "day", "week", "month"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Month-aligned ranges compare with the same days of earlier months instead of the same number of days.
    pub monthly: bool,
}

pub fn parse(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

pub fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// The day grain starts on the last seven days that have ended, so a new screen compares whole days.
pub fn default_preset(grain: &str) -> &'static str {
    match grain {
        "hour" => "today",
        "week" => "last8w",
        "month" => "last6m",
        _ => "last7_done",
    }
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    d.with_day(1).expect("day 1 exists")
}

/// The same day `n` months away; the day is clamped to the month's last day.
pub fn shift_months(d: NaiveDate, n: i32) -> NaiveDate {
    let total = d.year() * 12 + d.month0() as i32 + n;
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    let mut day = d.day();
    loop {
        if let Some(x) = NaiveDate::from_ymd_opt(y, m, day) {
            return x;
        }
        day -= 1;
    }
}

fn is_month_end(d: NaiveDate) -> bool {
    (d + Duration::days(1)).day() == 1
}

impl Range {
    pub fn days(&self) -> i64 {
        (self.to - self.from).num_days() + 1
    }

    pub fn start_ymd(&self) -> String {
        ymd(self.from)
    }

    pub fn end_ymd(&self) -> String {
        ymd(self.to)
    }

    /// The period just before, of the same length (or the same days of the months before).
    pub fn previous(&self) -> Range {
        if self.monthly {
            let months = (self.to.year() * 12 + self.to.month0() as i32)
                - (self.from.year() * 12 + self.from.month0() as i32)
                + 1;
            let from = shift_months(self.from, -months);
            let to = if is_month_end(self.to) {
                first_of_month(shift_months(self.to, -months + 1)) - Duration::days(1)
            } else {
                shift_months(self.to, -months)
            };
            return Range {
                from,
                to,
                monthly: true,
            };
        }
        let to = self.from - Duration::days(1);
        Range {
            from: to - Duration::days(self.days() - 1),
            to,
            monthly: false,
        }
    }

    pub fn year_ago(&self) -> Range {
        Range {
            from: shift_months(self.from, -12),
            to: shift_months(self.to, -12),
            monthly: self.monthly,
        }
    }

    /// `previous`, `year` or `none`.
    pub fn compare(&self, mode: &str) -> Option<Range> {
        match mode {
            "none" => None,
            "year" => Some(self.year_ago()),
            _ => Some(self.previous()),
        }
    }
}

/// A preset (or `custom` with `from` and `to`) on the day `today`. Unknown presets use the grain's default.
pub fn resolve(preset: &str, from: &str, to: &str, grain: &str, today: NaiveDate) -> Range {
    let d = |n: i64| today - Duration::days(n);
    let r = |from: NaiveDate, to: NaiveDate| Range {
        from,
        to,
        monthly: false,
    };
    let m = |from: NaiveDate, to: NaiveDate| Range {
        from,
        to,
        monthly: true,
    };
    match preset {
        "today" => r(today, today),
        "yesterday" => r(d(1), d(1)),
        "this_week" => r(monday(today), today),
        "last_week" => r(
            monday(today) - Duration::days(7),
            monday(today) - Duration::days(1),
        ),
        "last7" => r(d(6), today),
        "last7_done" => r(d(7), d(1)),
        "last14" => r(d(13), today),
        "last30" => r(d(29), today),
        "last90" => r(d(89), today),
        "last8w" => r(monday(today) - Duration::days(49), today),
        "this_month" => m(first_of_month(today), today),
        "last_month" => m(
            first_of_month(shift_months(today, -1)),
            first_of_month(today) - Duration::days(1),
        ),
        "last6m" => m(first_of_month(shift_months(today, -5)), today),
        "last12m" => m(first_of_month(shift_months(today, -11)), today),
        "custom" => match (parse(from), parse(to)) {
            (Some(a), Some(b)) => {
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                let b = b.min(a + Duration::days(3660));
                Range {
                    from: a,
                    to: b,
                    monthly: a.day() == 1 && is_month_end(b),
                }
            }
            _ => resolve(default_preset(grain), "", "", grain, today),
        },
        _ => resolve(default_preset(grain), "", "", grain, today),
    }
}

/// Date conditions on records (`today`, `this_week`, `last_week`, `this_month`, `last_month`, `last_n_days`, `between`).
pub fn condition_range(op: &str, values: &[String], n: f64, today: NaiveDate) -> Option<Range> {
    match op {
        "today" | "this_week" | "last_week" | "this_month" | "last_month" => {
            Some(resolve(op, "", "", "day", today))
        }
        "last_n_days" => {
            let n = (n.round() as i64).clamp(1, 3650);
            Some(Range {
                from: today - Duration::days(n - 1),
                to: today,
                monthly: false,
            })
        }
        "between" => {
            let a = parse(values.first()?)?;
            let b = values.get(1).and_then(|s| parse(s)).unwrap_or(a);
            Some(Range {
                from: a.min(b),
                to: a.max(b),
                monthly: false,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        parse(s).unwrap()
    }

    #[test]
    fn presets_and_previous_periods() {
        let today = day("2026-12-21"); // Monday
        let w = resolve("last7", "", "", "day", today);
        assert_eq!(
            (w.start_ymd(), w.end_ymd()),
            ("2026-12-15".into(), "2026-12-21".into())
        );
        let p = w.previous();
        assert_eq!(
            (p.start_ymd(), p.end_ymd()),
            ("2026-12-08".into(), "2026-12-14".into())
        );
        let lw = resolve("last_week", "", "", "day", today);
        assert_eq!(
            (lw.start_ymd(), lw.end_ymd()),
            ("2026-12-14".into(), "2026-12-20".into())
        );
        let tw = resolve("this_week", "", "", "day", today);
        assert_eq!(tw.from, today);
        let h = resolve("bogus", "", "", "hour", today);
        assert_eq!((h.from, h.to), (today, today));
        assert_eq!(h.previous().from, day("2026-12-20"));
    }

    #[test]
    fn months_compare_with_months() {
        let today = day("2026-03-31");
        let lm = resolve("last_month", "", "", "month", today);
        assert_eq!(
            (lm.start_ymd(), lm.end_ymd()),
            ("2026-02-01".into(), "2026-02-28".into())
        );
        let p = lm.previous();
        assert_eq!(
            (p.start_ymd(), p.end_ymd()),
            ("2026-01-01".into(), "2026-01-31".into())
        );
        let tm = resolve("this_month", "", "", "month", day("2026-12-21"));
        let p = tm.previous();
        assert_eq!(
            (p.start_ymd(), p.end_ymd()),
            ("2026-11-01".into(), "2026-11-21".into())
        );
        let y = tm.year_ago();
        assert_eq!(y.start_ymd(), "2025-12-01");
        assert_eq!(shift_months(day("2024-02-29"), -12), day("2023-02-28"));
        assert_eq!(shift_months(day("2026-01-31"), -2), day("2025-11-30"));
        let six = resolve("last6m", "", "", "month", day("2026-12-21"));
        assert_eq!(six.start_ymd(), "2026-07-01");
        assert_eq!(six.previous().start_ymd(), "2026-01-01");
        assert!(tm.compare("none").is_none());
    }

    #[test]
    fn custom_ranges_and_conditions() {
        let today = day("2026-12-21");
        let c = resolve("custom", "2026-12-20", "2026-12-01", "day", today);
        assert_eq!(
            (c.start_ymd(), c.end_ymd()),
            ("2026-12-01".into(), "2026-12-20".into())
        );
        assert!(!c.monthly);
        let full = resolve("custom", "2026-11-01", "2026-11-30", "day", today);
        assert!(full.monthly);
        assert_eq!(full.previous().end_ymd(), "2026-10-31");
        let bad = resolve("custom", "x", "", "day", today);
        assert_eq!(bad.days(), 7);
        let n = condition_range("last_n_days", &[], 3.0, today).unwrap();
        assert_eq!(n.start_ymd(), "2026-12-19");
        let b = condition_range(
            "between",
            &["2026-12-10".into(), "2026-12-05".into()],
            0.0,
            today,
        )
        .unwrap();
        assert_eq!(
            (b.start_ymd(), b.end_ymd()),
            ("2026-12-05".into(), "2026-12-10".into())
        );
        assert!(condition_range("eq", &[], 0.0, today).is_none());
    }
}
