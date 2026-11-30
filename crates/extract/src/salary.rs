use std::sync::LazyLock;

use jobhunt_core::{Salary, SalaryPeriod};
use regex::Regex;

static RANGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
        (?P<cur>[$€£₹]|usd|eur|gbp|cad|aud|inr|pkr)?\s*
        (?P<a>\d{1,3}(?:[,.\s]\d{3})*|\d+)(?:\.\d+)?\s*(?P<ka>k)?
        \s*(?:-|–|—|to)\s*
        (?P<cur2>[$€£₹]|usd|eur|gbp|cad|aud|inr|pkr)?\s*
        (?P<b>\d{1,3}(?:[,.\s]\d{3})*|\d+)(?:\.\d+)?\s*(?P<kb>k)?
        (?P<tail>\s*(?:usd|eur|gbp|cad|aud|inr|pkr))?
        (?P<per>\s*(?:/|per\s+|an?\s+)(?:yr|year|annum|hr|hour|h|month|mo|day))?
        ",
    )
    .unwrap()
});

static SINGLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?P<cur>[$€£₹])\s*(?P<a>\d{1,3}(?:,\d{3})+|\d+)\s*(?P<ka>k)?(?P<per>\s*(?:/|per\s+)(?:yr|year|hr|hour|h|month|mo))?")
        .unwrap()
});

fn currency(sym: &str) -> Option<String> {
    let c = match sym.trim().to_ascii_lowercase().as_str() {
        "$" | "usd" => "USD",
        "€" | "eur" => "EUR",
        "£" | "gbp" => "GBP",
        "₹" | "inr" => "INR",
        "cad" => "CAD",
        "aud" => "AUD",
        "pkr" => "PKR",
        _ => return None,
    };
    Some(c.to_string())
}

fn amount(digits: &str, k: bool) -> Option<f64> {
    let n: f64 = digits
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    Some(if k { n * 1000.0 } else { n })
}

fn period(s: &str) -> SalaryPeriod {
    let s = s.to_ascii_lowercase();
    if s.contains("hr") || s.contains("hour") || s.ends_with('h') {
        SalaryPeriod::Hour
    } else if s.contains("mo") {
        SalaryPeriod::Month
    } else if s.contains("day") {
        SalaryPeriod::Day
    } else {
        SalaryPeriod::Year
    }
}

/// Find the first plausible salary in free text. Requires a currency marker
/// or a `k` suffix so phone numbers and years aren't mistaken for pay.
pub fn parse_salary(text: &str) -> Option<Salary> {
    for c in RANGE.captures_iter(text) {
        let cur = c
            .name("cur")
            .or(c.name("cur2"))
            .or(c.name("tail"))
            .and_then(|m| currency(m.as_str()));
        let ka = c.name("ka").is_some();
        let kb = c.name("kb").is_some();
        if cur.is_none() && !(ka || kb) {
            continue;
        }
        // "120-150k" means both ends are thousands.
        let (Some(a), Some(b)) = (amount(&c["a"], ka || kb), amount(&c["b"], kb || ka)) else {
            continue;
        };
        if !(a > 0.0 && b >= a && b < 10_000_000.0) {
            continue;
        }
        let per = c
            .name("per")
            .map(|m| period(m.as_str()))
            .unwrap_or(SalaryPeriod::Year);
        if per == SalaryPeriod::Year && b < 1000.0 {
            continue; // "$10-20" without a period is probably hourly or noise
        }
        return Some(Salary {
            min: Some(a),
            max: Some(b),
            currency: cur,
            period: per,
        });
    }
    let c = SINGLE.captures(text)?;
    let a = amount(&c["a"], c.name("ka").is_some())?;
    let per = c
        .name("per")
        .map(|m| period(m.as_str()))
        .unwrap_or(SalaryPeriod::Year);
    if per == SalaryPeriod::Year && a < 10_000.0 {
        return None;
    }
    Some(Salary {
        min: Some(a),
        max: None,
        currency: currency(&c["cur"]),
        period: per,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let s = parse_salary("Senior Rust | Remote | $120k - $160k + equity").unwrap();
        assert_eq!(
            (s.min, s.max, s.currency.as_deref()),
            (Some(120_000.0), Some(160_000.0), Some("USD"))
        );

        let s = parse_salary("€70,000–90,000 per year").unwrap();
        assert_eq!(
            (s.min, s.max, s.currency.as_deref()),
            (Some(70_000.0), Some(90_000.0), Some("EUR"))
        );

        let s = parse_salary("pay: 120-150k").unwrap();
        assert_eq!((s.min, s.max), (Some(120_000.0), Some(150_000.0)));

        let s = parse_salary("$60-80/hr contract").unwrap();
        assert_eq!(s.period, SalaryPeriod::Hour);
    }

    #[test]
    fn single_and_noise() {
        let s = parse_salary("Base salary $185,000").unwrap();
        assert_eq!((s.min, s.max), (Some(185_000.0), None));
        assert!(parse_salary("Founded 2015-2020, call 555-1234").is_none());
        assert!(parse_salary("We have 10-20 engineers").is_none());
    }
}
