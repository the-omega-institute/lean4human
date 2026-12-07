use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, ToSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TagCategory {
    Subject,
    Source,
    Form,
    Collection,
    Status,
    #[serde(rename = "source-status")]
    SourceStatus,
}

impl TagCategory {
    pub(crate) const ALL: [Self; 6] = [
        Self::Subject,
        Self::Source,
        Self::Form,
        Self::Collection,
        Self::Status,
        Self::SourceStatus,
    ];

    pub(crate) fn is_editorial(self) -> bool {
        matches!(
            self,
            Self::Subject | Self::Source | Self::Form | Self::Collection
        )
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Subject => "subject",
            Self::Source => "source",
            Self::Form => "form",
            Self::Collection => "collection",
            Self::Status => "status",
            Self::SourceStatus => "source-status",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tag {
    pub key: String,
    pub category: TagCategory,
    pub en: String,
    pub zh: String,
}

const SYSTEM_TAGS: &[(TagCategory, &str, &str, &str)] = &[
    (
        TagCategory::Status,
        "unproved",
        "Awaiting Lean verification",
        "待 Lean 验证",
    ),
    (
        TagCategory::Status,
        "proved",
        "Lean proved this statement",
        "Lean 已证明本题陈述",
    ),
    (
        TagCategory::Status,
        "disproved",
        "Lean disproved this statement",
        "Lean 已否证本题陈述",
    ),
    (
        TagCategory::SourceStatus,
        "written-result",
        "Result given in the original source",
        "原文给出结果",
    ),
    (
        TagCategory::SourceStatus,
        "open-question",
        "Open question or conjecture in the original source",
        "原文未解的问题或猜想",
    ),
    (
        TagCategory::SourceStatus,
        "unknown",
        "Original source status unknown",
        "原文状态待考",
    ),
];

pub(crate) fn system_tags() -> impl Iterator<Item = Tag> {
    SYSTEM_TAGS.iter().map(|&(category, key, en, zh)| Tag {
        category,
        key: key.to_owned(),
        en: en.to_owned(),
        zh: zh.to_owned(),
    })
}

pub(crate) fn system_key(category: TagCategory, key: &str) -> bool {
    SYSTEM_TAGS
        .iter()
        .any(|entry| entry.0 == category && entry.1 == key)
}

// Bilingual fallbacks for the subjects already used in the public catalog.
pub(crate) const LEGACY_LABELS: &[(&str, &str, TagCategory)] = &[
    ("Mathematics", "数学", TagCategory::Subject),
    ("Computer science", "计算机科学", TagCategory::Subject),
    ("Algorithms", "算法", TagCategory::Subject),
    ("Physics", "物理学", TagCategory::Subject),
    ("Kinematics", "运动学", TagCategory::Subject),
    ("Number theory", "数论", TagCategory::Subject),
    ("Arithmetic", "算术", TagCategory::Subject),
    ("Integration pilot", "集成试点", TagCategory::Collection),
];

impl Tag {
    pub(crate) fn from_subject(key: &str, english: Option<&str>, chinese: Option<&str>) -> Self {
        let known = known_label(key);
        let en = english.or(known.map(|entry| entry.0)).unwrap_or(key);
        Self {
            key: key.to_owned(),
            category: known.map_or(TagCategory::Subject, |entry| entry.2),
            en: en.to_owned(),
            zh: chinese
                .or(known.map(|entry| entry.1))
                .unwrap_or(en)
                .to_owned(),
        }
    }

    pub(crate) fn label(&self, locale: &str) -> &str {
        if locale == "zh" {
            &self.zh
        } else {
            &self.en
        }
    }

    pub(crate) fn legacy_subject(&self) -> bool {
        self.category == TagCategory::Subject
            || known_label(&self.key).is_some_and(|(_, _, category)| self.category == *category)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TagKeyAlias {
    pub category: TagCategory,
    pub key: String,
    pub alias: String,
}

pub(crate) fn known_label(key: &str) -> Option<&'static (&'static str, &'static str, TagCategory)> {
    LEGACY_LABELS.iter().find(|(en, zh, _)| {
        *en == key || *zh == key || en.to_ascii_lowercase().replace(' ', "-") == key
    })
}

pub(crate) fn english_key(key: &str) -> Option<String> {
    if let Some((en, _, _)) = known_label(key) {
        return Some(en.to_ascii_lowercase().replace(' ', "-"));
    }
    let valid = crate::catalog_policy::english_key(
        key.len(),
        crate::publishing::MAX_SUBJECT_BYTES,
        key.as_bytes().first().is_some_and(u8::is_ascii_lowercase),
        key.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        }),
    );
    valid.then(|| key.to_owned())
}

fn legacy_digest(key: &str) -> String {
    use ring::digest::{digest, SHA256};
    digest(&SHA256, key.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn legacy_key(key: &str) -> String {
    english_key(key).unwrap_or_else(|| disambiguated_key(key))
}

pub(crate) fn disambiguated_key(key: &str) -> String {
    // Different translations of one historical key must still resolve to the same filter.
    let english = key
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let stem = if english
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_lowercase)
    {
        english[..english.len().min(96)].trim_end_matches('-')
    } else {
        "legacy"
    };
    format!("{stem}-{}", legacy_digest(key))
}

pub(crate) fn saved_key<'a>(raw: &'a str, aliases: &'a [TagKeyAlias]) -> &'a str {
    aliases
        .iter()
        .find(|item| item.alias == raw)
        .map_or(raw, |item| item.key.as_str())
}
