//! Jalali and Gregorian conversion. A date is its number of days since 1970-01-01.
use Calendar::*;

/// The 33-year leap rule agrees with the astronomical calendar in these years.
const JALALI_YEARS: std::ops::RangeInclusive<i64> = 1277..=1435;
const ZODIAC: [&str; 12] = [
    "حمل",
    "ثور",
    "جوزا",
    "سرطان",
    "اسد",
    "سنبله",
    "میزان",
    "عقرب",
    "قوس",
    "جدی",
    "دلو",
    "حوت",
];
const JALALI_MONTHS: [&str; 12] = [
    "فروردین",
    "اردیبهشت",
    "خرداد",
    "تیر",
    "مرداد",
    "شهریور",
    "مهر",
    "آبان",
    "آذر",
    "دی",
    "بهمن",
    "اسفند",
];
const GREGORIAN_MONTHS: [&str; 12] = [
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
// 1970-01-01 was a Thursday
const WEEKDAYS_FA: [&str; 7] = [
    "پنجشنبه",
    "جمعه",
    "شنبه",
    "یکشنبه",
    "دوشنبه",
    "سه‌شنبه",
    "چهارشنبه",
];
const WEEKDAYS_EN: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Calendar {
    Jalali,
    Gregorian,
}

impl Calendar {
    pub fn month_name(self, month: i64) -> &'static str {
        match self {
            Jalali => JALALI_MONTHS[month as usize - 1],
            Gregorian => GREGORIAN_MONTHS[month as usize - 1],
        }
    }

    fn is_leap(self, y: i64) -> bool {
        match self {
            Jalali => matches!(y % 33, 1 | 5 | 9 | 13 | 17 | 22 | 26 | 30),
            Gregorian => y % 4 == 0 && (y % 100 != 0 || y % 400 == 0),
        }
    }

    fn month_len(self, y: i64, m: i64) -> i64 {
        match (self, m) {
            (Jalali, 1..=6) => 31,
            (Jalali, 12) => 29 + self.is_leap(y) as i64,
            (Jalali, _) | (Gregorian, 4 | 6 | 9 | 11) => 30,
            (Gregorian, 2) => 28 + self.is_leap(y) as i64,
            _ => 31,
        }
    }

    fn year_start(self, y: i64) -> i64 {
        let past = y - 1;
        match self {
            Jalali => {
                let leaps =
                    past / 33 * 8 + (1..=past % 33).filter(|&r| self.is_leap(r)).count() as i64;
                past * 365 + leaps - 492_268
            }
            Gregorian => past * 365 + past / 4 - past / 100 + past / 400 - 719_162,
        }
    }

    pub fn date(self, y: i64, m: i64, d: i64) -> Option<i64> {
        let valid = y >= 1 && (1..=12).contains(&m) && (1..=self.month_len(y, m)).contains(&d);
        valid
            .then(|| self.year_start(y) + (1..m).map(|m| self.month_len(y, m)).sum::<i64>() + d - 1)
    }

    /// (year, month, day)
    pub fn parts(self, date: i64) -> (i64, i64, i64) {
        let mut y = (date - self.year_start(1)) / 366 + 1;
        while self.year_start(y + 1) <= date {
            y += 1;
        }
        let (mut m, mut d) = (1, date - self.year_start(y) + 1);
        while d > self.month_len(y, m) {
            d -= self.month_len(y, m);
            m += 1;
        }
        (y, m, d)
    }
}

pub fn today() -> i64 {
    let now = crate::win::local_time();
    let mut parts = now[..10].split('-').map(|n| n.parse().unwrap_or(1));
    let mut next = || parts.next().unwrap_or(1);
    Gregorian.date(next(), next(), next()).unwrap_or_default()
}

pub fn persian_digits(n: impl ToString) -> String {
    n.to_string()
        .chars()
        .map(|c| {
            c.to_digit(10)
                .map_or(c, |d| char::from_u32(0x6F0 + d).unwrap())
        })
        .collect()
}

/// Years, months and days between two dates, counted in the calendar the date was given in.
fn distance(date: i64, today: i64, cal: Calendar) -> String {
    if date == today {
        return "امروز".into();
    }
    let (first, last) = (date.min(today), date.max(today));
    let (a, b) = (cal.parts(first), cal.parts(last));
    let months = (b.0 - a.0) * 12 + b.1 - a.1 - (b.2 < a.2) as i64;
    let (y, m) = (a.0 + (a.1 - 1 + months) / 12, (a.1 - 1 + months) % 12 + 1);
    let moved = cal.date(y, m, a.2.min(cal.month_len(y, m))).unwrap();
    let text: Vec<_> = [
        (months / 12, "سال"),
        (months % 12, "ماه"),
        (last - moved, "روز"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, unit)| format!("{} {unit}", persian_digits(*n)))
    .collect();
    let total = if months > 0 {
        format!(" ({} روز)", persian_digits(last - first))
    } else {
        String::new()
    };
    format!(
        "{} {}{total}",
        text.join(" و "),
        if today > date {
            "گذشته"
        } else {
            "مانده"
        }
    )
}

#[derive(Debug, PartialEq)]
pub struct DateInfo {
    pub fa_long: String,
    pub fa: String,
    pub en_long: String,
    pub en: String,
    pub distance: String,
    pub zodiac: &'static str,
    pub leap: String,
}

/// Everything the date page shows for a day of `cal`, or why it cannot.
pub fn describe(
    cal: Calendar,
    y: i64,
    m: i64,
    d: i64,
    today: i64,
) -> Result<DateInfo, &'static str> {
    let date = cal.date(y, m, d).ok_or("این ماه چنین روزی ندارد.")?;
    let (jy, jm, jd) = Jalali.parts(date);
    if !JALALI_YEARS.contains(&jy) {
        return Err("فقط سال‌های ۱۲۷۷ تا ۱۴۳۵ شمسی (۱۸۹۸ تا ۲۰۵۷ میلادی) تبدیل می‌شوند.");
    }
    let (gy, gm, gd) = Gregorian.parts(date);
    let weekday = date.rem_euclid(7) as usize;
    let fa = persian_digits;
    Ok(DateInfo {
        fa_long: format!(
            "{} {} {} {}",
            WEEKDAYS_FA[weekday],
            fa(jd),
            Jalali.month_name(jm),
            fa(jy)
        ),
        fa: format!("{jy}/{jm:02}/{jd:02}"),
        en_long: format!(
            "{}, {} {gd}, {gy}",
            WEEKDAYS_EN[weekday],
            Gregorian.month_name(gm)
        ),
        en: format!("{gy}-{gm:02}-{gd:02}"),
        distance: distance(date, today, cal),
        zodiac: ZODIAC[jm as usize - 1],
        leap: format!(
            "سال {} کبیسه {}",
            fa(y),
            if cal.is_leap(y) { "است" } else { "نیست" }
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_described_in_both_calendars() {
        let today = Gregorian.date(2026, 12, 27).unwrap();
        let info = describe(Jalali, 1277, 1, 1, today).unwrap();
        assert_eq!(
            info,
            DateInfo {
                fa_long: "دوشنبه ۱ فروردین ۱۲۷۷".into(),
                fa: "1277/01/01".into(),
                en_long: "Monday, March 21, 1898".into(),
                en: "1898-03-21".into(),
                distance: "۱۲۸ سال و ۹ ماه و ۵ روز گذشته (۴۷۰۳۲ روز)".into(),
                zodiac: "حمل",
                leap: "سال ۱۲۷۷ کبیسه نیست".into(),
            }
        );
        assert_eq!(describe(Gregorian, 1898, 3, 21, today).unwrap().fa, info.fa);
        let distance = |d| describe(Gregorian, 2026, 12, d, today).unwrap().distance;
        assert_eq!(
            (distance(27), distance(30)),
            ("امروز".into(), "۳ روز مانده".into())
        );
    }

    #[test]
    fn days_that_do_not_exist_or_are_out_of_range_are_refused() {
        assert!(
            describe(Jalali, 1403, 12, 30, 0).is_ok() && describe(Jalali, 1404, 12, 30, 0).is_err()
        );
        assert!(
            describe(Gregorian, 2024, 2, 29, 0).is_ok()
                && describe(Gregorian, 2025, 2, 29, 0).is_err()
        );
        assert!(
            describe(Jalali, 1435, 12, 29, 0).is_ok() && describe(Jalali, 1436, 1, 1, 0).is_err()
        );
        assert!(describe(Jalali, 1276, 12, 29, 0).is_err());
    }

    #[test]
    fn every_day_converts_back() {
        for date in Jalali.date(1277, 1, 1).unwrap()..Jalali.date(1436, 1, 1).unwrap() {
            for cal in [Jalali, Gregorian] {
                let (y, m, d) = cal.parts(date);
                assert_eq!(cal.date(y, m, d), Some(date));
            }
        }
    }
}
