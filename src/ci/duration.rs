//! Go's `time.ParseDuration`, which the configuration's intervals are written for.

/// A duration such as `90s`, `1h30m` or `1.5h`, in nanoseconds; nothing if it is not one.
pub fn parse_duration(text: &str) -> Option<i64> {
    let mut rest = text;
    let negative = rest.starts_with('-');
    if let Some(unsigned) = rest.strip_prefix(['-', '+']) {
        rest = unsigned;
    }
    if rest == "0" {
        return Some(0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    while !rest.is_empty() {
        if !rest.starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
            return None;
        }
        let whole_len = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let mut whole: u64 = 0;
        for digit in rest[..whole_len].bytes() {
            whole = whole.checked_mul(10)?.checked_add(u64::from(digit - b'0'))?;
            if whole > 1 << 63 {
                return None;
            }
        }
        rest = &rest[whole_len..];
        let mut fraction: u64 = 0;
        let mut scale: f64 = 1.0;
        let mut fraction_len = 0;
        if let Some(after) = rest.strip_prefix('.') {
            fraction_len = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let mut overflow = false;
            for digit in after[..fraction_len].bytes() {
                if overflow {
                    continue;
                }
                if fraction > ((1 << 63) - 1) / 10 {
                    overflow = true;
                    continue;
                }
                let next = fraction * 10 + u64::from(digit - b'0');
                if next > 1 << 63 {
                    overflow = true;
                    continue;
                }
                fraction = next;
                scale *= 10.0;
            }
            rest = &after[fraction_len..];
        }
        if whole_len == 0 && fraction_len == 0 {
            return None;
        }
        let unit_len = rest
            .find(|c: char| c == '.' || c.is_ascii_digit())
            .unwrap_or(rest.len());
        let unit: u64 = match &rest[..unit_len] {
            "ns" => 1,
            "us" | "µs" | "μs" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => return None,
        };
        rest = &rest[unit_len..];
        if whole > (1 << 63) / unit {
            return None;
        }
        let mut value = whole * unit;
        if fraction > 0 {
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let part = (fraction as f64 * (unit as f64 / scale)) as u64;
            value = value.checked_add(part)?;
            if value > 1 << 63 {
                return None;
            }
        }
        total = total.checked_add(value)?;
        if total > 1 << 63 {
            return None;
        }
    }
    if negative {
        return Some(if total == 1 << 63 {
            i64::MIN
        } else {
            -i64::try_from(total).ok()?
        });
    }

    i64::try_from(total).ok()
}
