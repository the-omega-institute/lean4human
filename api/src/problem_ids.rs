use mongodb::bson::{doc, oid::ObjectId, Document};
use time::{Date, Month, OffsetDateTime, Time};

pub(crate) const MAX_ID_BYTES: usize = 100;
const MAX_HEX_BYTES: usize = 16;
const MAX_SLUG_BYTES: usize = MAX_ID_BYTES - "L4H-YYYYMMDD-HHMMSS--".len() - MAX_HEX_BYTES;

pub(crate) fn assigned_filter() -> Document {
    doc! {"problemId": {"$type": "string"}}
}

fn valid_date(day: &str) -> bool {
    if day.len() != 8 || !day.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let year = day[..4].parse().expect("ASCII year");
    let month = Month::try_from(day[4..6].parse::<u8>().expect("ASCII month"));
    let day = day[6..].parse().expect("ASCII day");
    year > 0 && month.is_ok_and(|month| Date::from_calendar_date(year, month, day).is_ok())
}

fn valid_time(clock: &str) -> bool {
    if clock.len() != 6 || !clock.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let hour = clock[..2].parse().expect("ASCII hour");
    let minute = clock[2..4].parse().expect("ASCII minute");
    let second = clock[4..].parse().expect("ASCII second");
    Time::from_hms(hour, minute, second).is_ok()
}

fn phrase(slug: &str) -> bool {
    slug.bytes().any(|byte| byte.is_ascii_alphabetic())
        && slug
            .split('-')
            .all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

pub(crate) fn valid_slug(slug: &str) -> bool {
    slug.len() <= MAX_SLUG_BYTES && phrase(slug)
}

pub(crate) fn default_slug(title: &str) -> Option<String> {
    if !title.is_ascii() {
        return None;
    }
    let mut slug = String::new();
    for word in title.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some((first, rest)) = word.split_at_checked(1) {
            slug.push_str(&first.to_ascii_uppercase());
            slug.push_str(rest);
        }
    }
    valid_slug(&slug).then_some(slug)
}

pub(crate) fn valid(value: &str) -> bool {
    if value.len() > MAX_ID_BYTES {
        return false;
    }
    let mut parts = value.splitn(5, '-');
    let (Some("L4H"), Some(date), Some(clock), Some(hex), Some(slug)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    valid_date(date)
        && valid_time(clock)
        && crate::publication_policy::valid_suffix_width(hex.len())
        && hex
            .bytes()
            .all(|digit| matches!(digit, b'0'..=b'9' | b'A'..=b'F'))
        && phrase(slug)
}

// Each candidate reserves its timestamp and suffix across all proposition phrases.
pub(crate) fn candidates(id: ObjectId, slug: &str) -> impl Iterator<Item = (String, String)> + '_ {
    let timestamp = OffsetDateTime::from_unix_timestamp(id.timestamp().timestamp_millis() / 1000)
        .expect("ObjectId's u32 timestamp fits OffsetDateTime");
    let stamp = format!(
        "L4H-{:04}{:02}{:02}-{:02}{:02}{:02}",
        timestamp.year(),
        u8::from(timestamp.month()),
        timestamp.day(),
        timestamp.hour(),
        timestamp.minute(),
        timestamp.second()
    );
    let hex = id.to_hex().to_ascii_uppercase();
    (0..)
        .map_while(crate::publication_policy::suffix_width)
        .map(move |width| {
            let prefix = format!("{stamp}-{}", &hex[hex.len() - width..]);
            (format!("{prefix}-{slug}"), prefix)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_canonical_repository_names() {
        for width in (4..=16).step_by(2) {
            assert!(valid(&format!(
                "L4H-20240229-070809-{}-P-Implies-Q",
                "A".repeat(width)
            )));
        }
        for prefix in [
            "L4H-20260229-070809-1234",
            "L4H-20240229-240000-1234",
            "L4H-20240229-076009-1234",
            "L4H-20240229-070860-1234",
            "L4H-20240229-070809-123",
            "L4H-20240229-070809-12345",
            "L4H-20240229-070809-1234567890ABCDEF12",
            "L4H-20240229-070809-12af",
            "L4H-20240229-070809-12AG",
            "l4h-20240229-070809-1234",
        ] {
            assert!(!valid(&format!("{prefix}-P")));
        }
        for slug in [
            "",
            "123",
            " Résultat",
            "P--Q",
            "-P",
            "P-",
            "P_Q",
            "P.Q",
            "P/Q",
        ] {
            assert!(!valid(&format!("L4H-20240229-070809-0000-{slug}")));
        }
        assert!(valid(&format!(
            "L4H-20240229-070809-ABCD-{}",
            "a".repeat(75)
        )));
        assert!(!valid(&format!(
            "L4H-20240229-070809-ABCD-{}",
            "a".repeat(76)
        )));
    }

    #[test]
    fn extends_the_same_draft_tail_and_preserves_utc_time() {
        let id = ObjectId::parse_str("6b0f5f7f0123456789abcdef").unwrap();
        let slug = "x".repeat(MAX_SLUG_BYTES);
        assert!(valid_slug(&slug));
        assert!(!valid_slug(&"x".repeat(MAX_SLUG_BYTES + 1)));
        let ids: Vec<_> = candidates(id, &slug).collect();
        for ((value, prefix), hex) in ids.iter().zip([
            "CDEF",
            "ABCDEF",
            "89ABCDEF",
            "6789ABCDEF",
            "456789ABCDEF",
            "23456789ABCDEF",
            "0123456789ABCDEF",
        ]) {
            assert_eq!(prefix, &format!("L4H-20261201-235959-{hex}"));
            assert_eq!(value, &format!("{prefix}-{slug}"));
            assert!(valid(value));
        }
        assert_eq!(ids.last().unwrap().0.len(), MAX_ID_BYTES);
        let midnight = ObjectId::parse_str("6b0f5f800123456789abcdef").unwrap();
        assert_eq!(
            candidates(midnight, "P").next().unwrap().0,
            "L4H-20261202-000000-CDEF-P"
        );
    }

    #[test]
    fn derives_an_ascii_phrase_from_the_title() {
        assert_eq!(
            default_slug("  Every even integer, above 2. ").as_deref(),
            Some("EveryEvenIntegerAbove2")
        );
        assert!(default_slug("偶数定理").is_none());
        assert!(default_slug(&"x".repeat(MAX_SLUG_BYTES + 1)).is_none());
    }
}
