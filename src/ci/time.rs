//! Instants written the way the Go app wrote them: RFC 3339 in UTC with only the fractional
//! digits needed, and year one for "never".

use std::fmt;

use laravel::time::{SignedDuration, Timestamp, tz::TimeZone};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Seconds from the Unix epoch back to `0001-01-01T00:00:00Z`, Go's zero time.
const ZERO_SECONDS: i64 = -62_135_596_800;

/// An instant in UTC. Its default is Go's zero time, which is what an unknown time serializes as.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(pub Timestamp);

impl Time {
    pub fn now() -> Self {
        Self(Timestamp::now())
    }

    pub fn zero() -> Self {
        Self(Timestamp::new(ZERO_SECONDS, 0).expect("year one is a valid instant"))
    }

    pub fn is_zero(&self) -> bool {
        *self == Self::zero()
    }

    /// Whole milliseconds from `earlier` to this instant, truncated toward zero.
    pub fn millis_since(&self, earlier: Self) -> i64 {
        let duration: SignedDuration = self.0.duration_since(earlier.0);
        i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
    }

    pub fn plus_seconds(&self, seconds: i64) -> Self {
        Self(
            self.0
                .checked_add(SignedDuration::from_secs(seconds))
                .unwrap_or(Timestamp::MAX),
        )
    }

    /// RFC 3339 to the second, as Go's `time.RFC3339`.
    pub fn to_seconds_text(&self) -> String {
        let text = self.to_string();
        match text.split_once('.') {
            Some((whole, _)) => format!("{whole}Z"),
            None => text,
        }
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::zero()
    }
}

impl From<Timestamp> for Time {
    fn from(value: Timestamp) -> Self {
        Self(value)
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = self.0.to_zoned_datetime(TimeZone::UTC).datetime();
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            at.year(),
            at.month(),
            at.day(),
            at.hour(),
            at.minute(),
            at.second()
        )?;
        let nanos = at.subsec_nanosecond();
        if nanos != 0 {
            let digits = format!("{nanos:09}");
            write!(f, ".{}", digits.trim_end_matches('0'))?;
        }
        f.write_str("Z")
    }
}

impl fmt::Debug for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Time {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<Timestamp>().map(Self).map_err(serde::de::Error::custom)
    }
}

/// A provider's timestamp: strict RFC 3339 after the Unix epoch, or nothing.
pub fn timestamp(raw: &str) -> Option<Time> {
    let bytes = raw.as_bytes();
    let digits =
        |range: std::ops::Range<usize>| bytes.get(range).is_some_and(|part| part.iter().all(u8::is_ascii_digit));
    let shape = digits(0..4)
        && bytes.get(4) == Some(&b'-')
        && digits(5..7)
        && bytes.get(7) == Some(&b'-')
        && digits(8..10)
        && bytes.get(10) == Some(&b'T')
        && digits(11..13)
        && bytes.get(13) == Some(&b':')
        && digits(14..16)
        && bytes.get(16) == Some(&b':')
        && digits(17..19);
    if !shape {
        return None;
    }
    let mut rest = &raw[19..];
    if let Some(fraction) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(',')) {
        let end = fraction.find(|c: char| !c.is_ascii_digit()).unwrap_or(fraction.len());
        if end == 0 {
            return None;
        }
        rest = &fraction[end..];
    }
    let offset = rest == "Z" || {
        let part = rest.as_bytes();
        part.len() == 6
            && matches!(part[0], b'+' | b'-')
            && part[1..3].iter().all(u8::is_ascii_digit)
            && part[3] == b':'
            && part[4..6].iter().all(u8::is_ascii_digit)
    };
    if !offset {
        return None;
    }
    let parsed: Timestamp = raw.replace(',', ".").parse().ok()?;

    (parsed > Timestamp::UNIX_EPOCH).then_some(Time(parsed))
}

/// A field that may be `null` where a value is expected, as Go's JSON decoding allows.
pub fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}
