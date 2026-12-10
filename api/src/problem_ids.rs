use crate::repository_policy::{self, IdentifierField, MAX_SLUG_BYTES};
pub(crate) use crate::repository_policy::{valid_new_slug, MAX_ID_BYTES};
use mongodb::bson::{doc, oid::ObjectId, Document};
use time::{Date, Month, OffsetDateTime, Time};

// verus-boundary 2c435b9b4124c6fb9a59e8567a88703ccf93f5781826dd39402be011f65babff Encodes MongoDB's BSON predicate for assigned string identifiers.
pub(crate) fn assigned_filter() -> Document {
    doc! {"problemId": {"$type": "string"}}
}

// verus-boundary c989d5f0508073e899ce0d0fee59b33389d072b2a20b09d9916bfbde8060aabe Parses the verified decimal field into year, month and day and delegates calendar-date validity to time::Date.
fn valid_date(day: &str) -> bool {
    if day.len() != 8
        || !repository_policy::identifier_field(day.as_bytes(), IdentifierField::Decimal)
    {
        return false;
    }
    let year = day[..4].parse().expect("ASCII year");
    let month = Month::try_from(day[4..6].parse::<u8>().expect("ASCII month"));
    let day = day[6..].parse().expect("ASCII day");
    year > 0 && month.is_ok_and(|month| Date::from_calendar_date(year, month, day).is_ok())
}

// verus-boundary 596adf9558d6616db2180b4c36a66448d1d7c9663e0b404d3164918ce8f3170b Parses the verified decimal field into hour, minute and second and delegates clock validity to time::Time.
fn valid_time(clock: &str) -> bool {
    if clock.len() != 6
        || !repository_policy::identifier_field(clock.as_bytes(), IdentifierField::Decimal)
    {
        return false;
    }
    let hour = clock[..2].parse().expect("ASCII hour");
    let minute = clock[2..4].parse().expect("ASCII minute");
    let second = clock[4..].parse().expect("ASCII second");
    Time::from_hms(hour, minute, second).is_ok()
}

// verus-boundary 29bf67010792ddff7ecda6e61166b5e011e5b75225acc1af136ee3d6ff6717e0 Borrows the URL segment bytes for the verified bounded_phrase and identifier_field decisions.
pub(crate) fn valid_slug(slug: &str) -> bool {
    repository_policy::bounded_phrase(
        slug.len(),
        MAX_SLUG_BYTES,
        repository_policy::identifier_field(slug.as_bytes(), IdentifierField::Phrase),
    )
}

// verus-boundary 88f656ab394b9f99e9122a8a8662cf4a186a2d9b2b1994755d30dde623a8ce35 Converts the bytes from verified title_slug to a UTF-8 string and applies valid_slug to the resulting public identifier.
pub(crate) fn default_slug(title: &str) -> Option<String> {
    let slug = String::from_utf8(repository_policy::title_slug(title.as_bytes())?).ok()?;
    valid_slug(&slug).then_some(slug)
}

// verus-boundary b51185e2847bab955a369dee04c84b9f0527140be7221ef95b47369f4aad8ced Splits the public identifier into its five serialized fields, checks the size and prefix, and supplies their decoded validations to assignable_identifier.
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
    repository_policy::assignable_identifier(
        valid_date(date),
        valid_time(clock),
        crate::publication_policy::valid_suffix_width(hex.len()),
        repository_policy::identifier_field(hex.as_bytes(), IdentifierField::UpperHex),
        repository_policy::identifier_field(slug.as_bytes(), IdentifierField::Phrase),
    )
}

// Each candidate reserves its timestamp and suffix across all proposition phrases.
// verus-boundary ff44d33dfc79b257192cac98ac4bb10d5af88bf6a35522c4dc50f013fd650e36 Formats the MongoDB ObjectId's UTC timestamp and its hexadecimal tail using the verified suffix_width progression.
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
    fn new_slugs_require_an_uppercase_initial_and_ascii_alphanumerics() {
        for slug in ["A", "AddingZeroPreservesEveryNat", "OEISA380056Mod4"] {
            assert!(valid_new_slug(slug), "{slug}");
        }
        for slug in [
            "",
            "123",
            "2AdicNorm",
            "lowercase",
            "P-Implies-Q",
            "A_B",
            "A B",
            "É",
            "A中",
        ] {
            assert!(!valid_new_slug(slug), "{slug}");
        }
        assert!(valid_new_slug(&"A".repeat(63)));
        assert!(!valid_new_slug(&"A".repeat(64)));
    }

    #[test]
    fn extends_the_same_draft_tail_and_preserves_utc_time() {
        let id = ObjectId::parse_str("6b0f5f7f0123456789abcdef").unwrap();
        let slug = "X".repeat(MAX_SLUG_BYTES);
        assert!(valid_new_slug(&slug));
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
