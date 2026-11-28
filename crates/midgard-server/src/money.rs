//! Amounts as providers write them (`"10.00"`, `10.5`) ↔ minor units, with the decimals ISO 4217 gives a currency.

/// Decimals of a currency (ISO 4217); two unless listed.
pub fn digits(currency: &str) -> u32 {
    match currency {
        "bif" | "clp" | "djf" | "gnf" | "isk" | "jpy" | "kmf" | "krw" | "pyg" | "rwf" | "ugx"
        | "vnd" | "vuv" | "xaf" | "xof" | "xpf" => 0,
        "bhd" | "iqd" | "jod" | "kwd" | "lyd" | "omr" | "tnd" => 3,
        _ => 2,
    }
}

/// Minor units → decimal string (`1000`, `eur` → `10.00`).
pub fn to_decimal(minor: i64, currency: &str) -> String {
    let d = digits(currency);
    if d == 0 {
        return minor.to_string();
    }
    let unit = 10_i64.pow(d);
    format!(
        "{}.{:0width$}",
        minor / unit,
        minor % unit,
        width = d as usize
    )
}

/// Decimal string → minor units. Extra decimals are fine as long as they are zeros (`10.000` for euros); anything
/// else (signs, exponents, a fraction of a cent) is `None`.
pub fn to_minor(value: &str, currency: &str) -> Option<i64> {
    let d = digits(currency) as usize;
    let (whole, frac) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > d {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let frac: i64 = if d == 0 {
        0
    } else {
        format!("{frac:0<d$}").parse().ok()?
    };
    whole.checked_mul(10_i64.pow(d as u32))?.checked_add(frac)
}

/// A JSON amount (number or string) → minor units.
pub fn json_minor(v: &serde_json::Value, currency: &str) -> Option<i64> {
    match v {
        serde_json::Value::String(s) => to_minor(s, currency),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_u64() {
                return to_minor(&i.to_string(), currency);
            }
            // A float as the provider meant it: the shortest text that reads back as the same number.
            let f = n.as_f64()?;
            if !f.is_finite() || f < 0.0 {
                return None;
            }
            to_minor(&format!("{f}"), currency)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn amounts_round_trip_with_the_currencys_decimals() {
        assert_eq!(to_decimal(1000, "eur"), "10.00");
        assert_eq!(to_decimal(1005, "usd"), "10.05");
        assert_eq!(to_decimal(1500, "jpy"), "1500");
        assert_eq!(to_decimal(1500, "kwd"), "1.500");
        assert_eq!(to_minor("10.00", "eur"), Some(1000));
        assert_eq!(to_minor("10", "eur"), Some(1000));
        assert_eq!(to_minor("10.5", "eur"), Some(1050));
        assert_eq!(to_minor("10.5000", "eur"), Some(1050));
        assert_eq!(to_minor("10.005", "eur"), None);
        assert_eq!(to_minor("1500", "jpy"), Some(1500));
        assert_eq!(to_minor("1500.0", "jpy"), Some(1500));
        assert_eq!(to_minor("1500.5", "jpy"), None);
        for bad in ["", ".5", "-1", "1e3", "1.2.3", " 1", "1,5"] {
            assert_eq!(to_minor(bad, "eur"), None, "{bad}");
        }
        assert_eq!(json_minor(&json!(10), "eur"), Some(1000));
        assert_eq!(json_minor(&json!(10.5), "eur"), Some(1050));
        assert_eq!(json_minor(&json!(19.99), "eur"), Some(1999));
        assert_eq!(json_minor(&json!("25.00"), "eur"), Some(2500));
        assert_eq!(json_minor(&json!(-1), "eur"), None);
        assert_eq!(json_minor(&json!(null), "eur"), None);
    }
}
