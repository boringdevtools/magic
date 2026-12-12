//! Ideas: one markdown file per product or feature idea in `.kh/ideas/<slug>.md`. Port of REF
//! `formats/ideas.ts`, the part the palette calls (`parse_idea`, `new_idea`, `log_idea`,
//! `find_ideas`, `idea_activity`, `slugify_words`, paths). Each part of a file has one write
//! rule: the summary is rewritten, the log only grows (newest first), challenges are checked off
//! but never removed, the braindump only grows. Every edit works on the text and leaves the parts
//! it does not own as they were.
//!
//! Times are `jiff::Zoned` (TS: local `Date`); the zone of `now` is "local".

use anyhow::{Result, bail};
use jiff::Zoned;

pub const IDEAS_FOLDER: &str = ".kh/ideas";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdeaStatus {
    Seed,
    Exploring,
    Committed,
    Shipped,
    Parked,
    Dropped,
}

impl IdeaStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seed => "seed",
            Self::Exploring => "exploring",
            Self::Committed => "committed",
            Self::Shipped => "shipped",
            Self::Parked => "parked",
            Self::Dropped => "dropped",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Seed,
            Self::Exploring,
            Self::Committed,
            Self::Shipped,
            Self::Parked,
            Self::Dropped,
        ]
        .into_iter()
        .find(|status| status.as_str() == value)
    }
}

/// Statuses an idea can still move on from; the overviews collapse the others.
pub const OPEN_IDEA_STATUSES: [IdeaStatus; 3] = [
    IdeaStatus::Seed,
    IdeaStatus::Exploring,
    IdeaStatus::Committed,
];

/// Lowercase kebab-case, 2-40 characters: safe in a path and easy to say.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IdeaSlug(String);

impl IdeaSlug {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

const SLUG_LENGTH: usize = 40;

/// `^[a-z0-9][a-z0-9-]{1,39}$`.
pub fn as_idea_slug(value: &str) -> Option<IdeaSlug> {
    let bytes = value.as_bytes();
    let ok = (2..=SLUG_LENGTH).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase() | bytes[0].is_ascii_digit()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    ok.then(|| IdeaSlug(value.to_string()))
}

pub fn idea_path(slug: &IdeaSlug) -> String {
    format!("{IDEAS_FOLDER}/{}.md", slug.as_str())
}

/// The slug an idea's file names, or `None` for any other path (subfolders included).
pub fn idea_slug_of(path: &str) -> Option<IdeaSlug> {
    let name = path.strip_prefix(".kh/ideas/")?.strip_suffix(".md")?;
    as_idea_slug(name)
}

/// NFKD with combining marks dropped, for the Latin, ligature and fullwidth ranges (no
/// normalization crate here; other scripts stay as they are and act as word separators).
#[rustfmt::skip]
const FOLD: &[(char, &str)] = &[
    ('ª', "a"), ('²', "2"), ('³', "3"), ('µ', "μ"), ('¹', "1"), ('º', "o"), ('¼', "1⁄4"),
    ('½', "1⁄2"), ('¾', "3⁄4"), ('À', "A"), ('Á', "A"), ('Â', "A"), ('Ã', "A"), ('Ä', "A"),
    ('Å', "A"), ('Ç', "C"), ('È', "E"), ('É', "E"), ('Ê', "E"), ('Ë', "E"), ('Ì', "I"), ('Í', "I"),
    ('Î', "I"), ('Ï', "I"), ('Ñ', "N"), ('Ò', "O"), ('Ó', "O"), ('Ô', "O"), ('Õ', "O"), ('Ö', "O"),
    ('Ù', "U"), ('Ú', "U"), ('Û', "U"), ('Ü', "U"), ('Ý', "Y"), ('à', "a"), ('á', "a"), ('â', "a"),
    ('ã', "a"), ('ä', "a"), ('å', "a"), ('ç', "c"), ('è', "e"), ('é', "e"), ('ê', "e"), ('ë', "e"),
    ('ì', "i"), ('í', "i"), ('î', "i"), ('ï', "i"), ('ñ', "n"), ('ò', "o"), ('ó', "o"), ('ô', "o"),
    ('õ', "o"), ('ö', "o"), ('ù', "u"), ('ú', "u"), ('û', "u"), ('ü', "u"), ('ý', "y"), ('ÿ', "y"),
    ('Ā', "A"), ('ā', "a"), ('Ă', "A"), ('ă', "a"), ('Ą', "A"), ('ą', "a"), ('Ć', "C"), ('ć', "c"),
    ('Ĉ', "C"), ('ĉ', "c"), ('Ċ', "C"), ('ċ', "c"), ('Č', "C"), ('č', "c"), ('Ď', "D"), ('ď', "d"),
    ('Ē', "E"), ('ē', "e"), ('Ĕ', "E"), ('ĕ', "e"), ('Ė', "E"), ('ė', "e"), ('Ę', "E"), ('ę', "e"),
    ('Ě', "E"), ('ě', "e"), ('Ĝ', "G"), ('ĝ', "g"), ('Ğ', "G"), ('ğ', "g"), ('Ġ', "G"), ('ġ', "g"),
    ('Ģ', "G"), ('ģ', "g"), ('Ĥ', "H"), ('ĥ', "h"), ('Ĩ', "I"), ('ĩ', "i"), ('Ī', "I"), ('ī', "i"),
    ('Ĭ', "I"), ('ĭ', "i"), ('Į', "I"), ('į', "i"), ('İ', "I"), ('Ĳ', "IJ"), ('ĳ', "ij"),
    ('Ĵ', "J"), ('ĵ', "j"), ('Ķ', "K"), ('ķ', "k"), ('Ĺ', "L"), ('ĺ', "l"), ('Ļ', "L"), ('ļ', "l"),
    ('Ľ', "L"), ('ľ', "l"), ('Ŀ', "L·"), ('ŀ', "l·"), ('Ń', "N"), ('ń', "n"), ('Ņ', "N"),
    ('ņ', "n"), ('Ň', "N"), ('ň', "n"), ('ŉ', "ʼn"), ('Ō', "O"), ('ō', "o"), ('Ŏ', "O"),
    ('ŏ', "o"), ('Ő', "O"), ('ő', "o"), ('Ŕ', "R"), ('ŕ', "r"), ('Ŗ', "R"), ('ŗ', "r"), ('Ř', "R"),
    ('ř', "r"), ('Ś', "S"), ('ś', "s"), ('Ŝ', "S"), ('ŝ', "s"), ('Ş', "S"), ('ş', "s"), ('Š', "S"),
    ('š', "s"), ('Ţ', "T"), ('ţ', "t"), ('Ť', "T"), ('ť', "t"), ('Ũ', "U"), ('ũ', "u"), ('Ū', "U"),
    ('ū', "u"), ('Ŭ', "U"), ('ŭ', "u"), ('Ů', "U"), ('ů', "u"), ('Ű', "U"), ('ű', "u"), ('Ų', "U"),
    ('ų', "u"), ('Ŵ', "W"), ('ŵ', "w"), ('Ŷ', "Y"), ('ŷ', "y"), ('Ÿ', "Y"), ('Ź', "Z"), ('ź', "z"),
    ('Ż', "Z"), ('ż', "z"), ('Ž', "Z"), ('ž', "z"), ('ſ', "s"), ('Ơ', "O"), ('ơ', "o"), ('Ư', "U"),
    ('ư', "u"), ('Ǆ', "DZ"), ('ǅ', "Dz"), ('ǆ', "dz"), ('Ǉ', "LJ"), ('ǈ', "Lj"), ('ǉ', "lj"),
    ('Ǌ', "NJ"), ('ǋ', "Nj"), ('ǌ', "nj"), ('Ǎ', "A"), ('ǎ', "a"), ('Ǐ', "I"), ('ǐ', "i"),
    ('Ǒ', "O"), ('ǒ', "o"), ('Ǔ', "U"), ('ǔ', "u"), ('Ǖ', "U"), ('ǖ', "u"), ('Ǘ', "U"), ('ǘ', "u"),
    ('Ǚ', "U"), ('ǚ', "u"), ('Ǜ', "U"), ('ǜ', "u"), ('Ǟ', "A"), ('ǟ', "a"), ('Ǡ', "A"), ('ǡ', "a"),
    ('Ǣ', "Æ"), ('ǣ', "æ"), ('Ǧ', "G"), ('ǧ', "g"), ('Ǩ', "K"), ('ǩ', "k"), ('Ǫ', "O"), ('ǫ', "o"),
    ('Ǭ', "O"), ('ǭ', "o"), ('Ǯ', "Ʒ"), ('ǯ', "ʒ"), ('ǰ', "j"), ('Ǳ', "DZ"), ('ǲ', "Dz"),
    ('ǳ', "dz"), ('Ǵ', "G"), ('ǵ', "g"), ('Ǹ', "N"), ('ǹ', "n"), ('Ǻ', "A"), ('ǻ', "a"),
    ('Ǽ', "Æ"), ('ǽ', "æ"), ('Ǿ', "Ø"), ('ǿ', "ø"), ('Ȁ', "A"), ('ȁ', "a"), ('Ȃ', "A"), ('ȃ', "a"),
    ('Ȅ', "E"), ('ȅ', "e"), ('Ȇ', "E"), ('ȇ', "e"), ('Ȉ', "I"), ('ȉ', "i"), ('Ȋ', "I"), ('ȋ', "i"),
    ('Ȍ', "O"), ('ȍ', "o"), ('Ȏ', "O"), ('ȏ', "o"), ('Ȑ', "R"), ('ȑ', "r"), ('Ȓ', "R"), ('ȓ', "r"),
    ('Ȕ', "U"), ('ȕ', "u"), ('Ȗ', "U"), ('ȗ', "u"), ('Ș', "S"), ('ș', "s"), ('Ț', "T"), ('ț', "t"),
    ('Ȟ', "H"), ('ȟ', "h"), ('Ȧ', "A"), ('ȧ', "a"), ('Ȩ', "E"), ('ȩ', "e"), ('Ȫ', "O"), ('ȫ', "o"),
    ('Ȭ', "O"), ('ȭ', "o"), ('Ȯ', "O"), ('ȯ', "o"), ('Ȱ', "O"), ('ȱ', "o"), ('Ȳ', "Y"), ('ȳ', "y"),
    ('Ḁ', "A"), ('ḁ', "a"), ('Ḃ', "B"), ('ḃ', "b"), ('Ḅ', "B"), ('ḅ', "b"), ('Ḇ', "B"), ('ḇ', "b"),
    ('Ḉ', "C"), ('ḉ', "c"), ('Ḋ', "D"), ('ḋ', "d"), ('Ḍ', "D"), ('ḍ', "d"), ('Ḏ', "D"), ('ḏ', "d"),
    ('Ḑ', "D"), ('ḑ', "d"), ('Ḓ', "D"), ('ḓ', "d"), ('Ḕ', "E"), ('ḕ', "e"), ('Ḗ', "E"), ('ḗ', "e"),
    ('Ḙ', "E"), ('ḙ', "e"), ('Ḛ', "E"), ('ḛ', "e"), ('Ḝ', "E"), ('ḝ', "e"), ('Ḟ', "F"), ('ḟ', "f"),
    ('Ḡ', "G"), ('ḡ', "g"), ('Ḣ', "H"), ('ḣ', "h"), ('Ḥ', "H"), ('ḥ', "h"), ('Ḧ', "H"), ('ḧ', "h"),
    ('Ḩ', "H"), ('ḩ', "h"), ('Ḫ', "H"), ('ḫ', "h"), ('Ḭ', "I"), ('ḭ', "i"), ('Ḯ', "I"), ('ḯ', "i"),
    ('Ḱ', "K"), ('ḱ', "k"), ('Ḳ', "K"), ('ḳ', "k"), ('Ḵ', "K"), ('ḵ', "k"), ('Ḷ', "L"), ('ḷ', "l"),
    ('Ḹ', "L"), ('ḹ', "l"), ('Ḻ', "L"), ('ḻ', "l"), ('Ḽ', "L"), ('ḽ', "l"), ('Ḿ', "M"), ('ḿ', "m"),
    ('Ṁ', "M"), ('ṁ', "m"), ('Ṃ', "M"), ('ṃ', "m"), ('Ṅ', "N"), ('ṅ', "n"), ('Ṇ', "N"), ('ṇ', "n"),
    ('Ṉ', "N"), ('ṉ', "n"), ('Ṋ', "N"), ('ṋ', "n"), ('Ṍ', "O"), ('ṍ', "o"), ('Ṏ', "O"), ('ṏ', "o"),
    ('Ṑ', "O"), ('ṑ', "o"), ('Ṓ', "O"), ('ṓ', "o"), ('Ṕ', "P"), ('ṕ', "p"), ('Ṗ', "P"), ('ṗ', "p"),
    ('Ṙ', "R"), ('ṙ', "r"), ('Ṛ', "R"), ('ṛ', "r"), ('Ṝ', "R"), ('ṝ', "r"), ('Ṟ', "R"), ('ṟ', "r"),
    ('Ṡ', "S"), ('ṡ', "s"), ('Ṣ', "S"), ('ṣ', "s"), ('Ṥ', "S"), ('ṥ', "s"), ('Ṧ', "S"), ('ṧ', "s"),
    ('Ṩ', "S"), ('ṩ', "s"), ('Ṫ', "T"), ('ṫ', "t"), ('Ṭ', "T"), ('ṭ', "t"), ('Ṯ', "T"), ('ṯ', "t"),
    ('Ṱ', "T"), ('ṱ', "t"), ('Ṳ', "U"), ('ṳ', "u"), ('Ṵ', "U"), ('ṵ', "u"), ('Ṷ', "U"), ('ṷ', "u"),
    ('Ṹ', "U"), ('ṹ', "u"), ('Ṻ', "U"), ('ṻ', "u"), ('Ṽ', "V"), ('ṽ', "v"), ('Ṿ', "V"), ('ṿ', "v"),
    ('Ẁ', "W"), ('ẁ', "w"), ('Ẃ', "W"), ('ẃ', "w"), ('Ẅ', "W"), ('ẅ', "w"), ('Ẇ', "W"), ('ẇ', "w"),
    ('Ẉ', "W"), ('ẉ', "w"), ('Ẋ', "X"), ('ẋ', "x"), ('Ẍ', "X"), ('ẍ', "x"), ('Ẏ', "Y"), ('ẏ', "y"),
    ('Ẑ', "Z"), ('ẑ', "z"), ('Ẓ', "Z"), ('ẓ', "z"), ('Ẕ', "Z"), ('ẕ', "z"), ('ẖ', "h"), ('ẗ', "t"),
    ('ẘ', "w"), ('ẙ', "y"), ('ẚ', "aʾ"), ('ẛ', "s"), ('Ạ', "A"), ('ạ', "a"), ('Ả', "A"),
    ('ả', "a"), ('Ấ', "A"), ('ấ', "a"), ('Ầ', "A"), ('ầ', "a"), ('Ẩ', "A"), ('ẩ', "a"), ('Ẫ', "A"),
    ('ẫ', "a"), ('Ậ', "A"), ('ậ', "a"), ('Ắ', "A"), ('ắ', "a"), ('Ằ', "A"), ('ằ', "a"), ('Ẳ', "A"),
    ('ẳ', "a"), ('Ẵ', "A"), ('ẵ', "a"), ('Ặ', "A"), ('ặ', "a"), ('Ẹ', "E"), ('ẹ', "e"), ('Ẻ', "E"),
    ('ẻ', "e"), ('Ẽ', "E"), ('ẽ', "e"), ('Ế', "E"), ('ế', "e"), ('Ề', "E"), ('ề', "e"), ('Ể', "E"),
    ('ể', "e"), ('Ễ', "E"), ('ễ', "e"), ('Ệ', "E"), ('ệ', "e"), ('Ỉ', "I"), ('ỉ', "i"), ('Ị', "I"),
    ('ị', "i"), ('Ọ', "O"), ('ọ', "o"), ('Ỏ', "O"), ('ỏ', "o"), ('Ố', "O"), ('ố', "o"), ('Ồ', "O"),
    ('ồ', "o"), ('Ổ', "O"), ('ổ', "o"), ('Ỗ', "O"), ('ỗ', "o"), ('Ộ', "O"), ('ộ', "o"), ('Ớ', "O"),
    ('ớ', "o"), ('Ờ', "O"), ('ờ', "o"), ('Ở', "O"), ('ở', "o"), ('Ỡ', "O"), ('ỡ', "o"), ('Ợ', "O"),
    ('ợ', "o"), ('Ụ', "U"), ('ụ', "u"), ('Ủ', "U"), ('ủ', "u"), ('Ứ', "U"), ('ứ', "u"), ('Ừ', "U"),
    ('ừ', "u"), ('Ử', "U"), ('ử', "u"), ('Ữ', "U"), ('ữ', "u"), ('Ự', "U"), ('ự', "u"), ('Ỳ', "Y"),
    ('ỳ', "y"), ('Ỵ', "Y"), ('ỵ', "y"), ('Ỷ', "Y"), ('ỷ', "y"), ('Ỹ', "Y"), ('ỹ', "y"),
    ('ﬀ', "ff"), ('ﬁ', "fi"), ('ﬂ', "fl"), ('ﬃ', "ffi"), ('ﬄ', "ffl"), ('ﬅ', "st"), ('ﬆ', "st"),
    ('！', "!"), ('＂', "\""), ('＃', "#"), ('＄', "$"), ('％', "%"), ('＆', "&"), ('＇', "'"),
    ('（', "("), ('）', ")"), ('＊', "*"), ('＋', "+"), ('，', ","), ('－', "-"), ('．', "."), ('／', "/"),
    ('０', "0"), ('１', "1"), ('２', "2"), ('３', "3"), ('４', "4"), ('５', "5"), ('６', "6"), ('７', "7"),
    ('８', "8"), ('９', "9"), ('：', ":"), ('；', ";"), ('＜', "<"), ('＝', "="), ('＞', ">"), ('？', "?"),
    ('＠', "@"), ('Ａ', "A"), ('Ｂ', "B"), ('Ｃ', "C"), ('Ｄ', "D"), ('Ｅ', "E"), ('Ｆ', "F"), ('Ｇ', "G"),
    ('Ｈ', "H"), ('Ｉ', "I"), ('Ｊ', "J"), ('Ｋ', "K"), ('Ｌ', "L"), ('Ｍ', "M"), ('Ｎ', "N"), ('Ｏ', "O"),
    ('Ｐ', "P"), ('Ｑ', "Q"), ('Ｒ', "R"), ('Ｓ', "S"), ('Ｔ', "T"), ('Ｕ', "U"), ('Ｖ', "V"), ('Ｗ', "W"),
    ('Ｘ', "X"), ('Ｙ', "Y"), ('Ｚ', "Z"), ('［', "["), ('＼', "\\"), ('］', "]"), ('＾', "^"),
    ('＿', "_"), ('｀', "`"), ('ａ', "a"), ('ｂ', "b"), ('ｃ', "c"), ('ｄ', "d"), ('ｅ', "e"), ('ｆ', "f"),
    ('ｇ', "g"), ('ｈ', "h"), ('ｉ', "i"), ('ｊ', "j"), ('ｋ', "k"), ('ｌ', "l"), ('ｍ', "m"), ('ｎ', "n"),
    ('ｏ', "o"), ('ｐ', "p"), ('ｑ', "q"), ('ｒ', "r"), ('ｓ', "s"), ('ｔ', "t"), ('ｕ', "u"), ('ｖ', "v"),
    ('ｗ', "w"), ('ｘ', "x"), ('ｙ', "y"), ('ｚ', "z"), ('｛', "{"), ('｜', "|"), ('｝', "}"), ('～', "~"),
];

fn fold(c: char) -> Option<&'static str> {
    if c.is_ascii() || ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    FOLD.binary_search_by_key(&c, |(from, _)| *from)
        .ok()
        .map(|i| FOLD[i].1)
}

/// The shared slug rule for ideas, clients and projects: words joined by `-`, cut at a word end
/// so it stays readable. Shorter than 2 characters means the text has no usable slug.
pub fn slugify_words(text: &str) -> String {
    let mut folded = String::new();
    for c in text.chars() {
        if ('\u{300}'..='\u{36f}').contains(&c) {
            continue;
        }
        match fold(c) {
            Some(to) => folded.push_str(to),
            None => folded.push(c),
        }
    }
    let lower = folded.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect();
    let mut slug = String::new();
    for word in &words {
        let next = if slug.is_empty() {
            (*word).to_string()
        } else {
            format!("{slug}-{word}")
        };
        if next.len() > SLUG_LENGTH {
            break;
        }
        slug = next;
    }
    if slug.is_empty() {
        slug = words
            .first()
            .map_or("", |w| w)
            .chars()
            .take(SLUG_LENGTH)
            .collect();
    }
    slug
}

/// A slug from a title; a title without letters or digits becomes `idea`.
pub fn slugify_idea_title(title: &str) -> IdeaSlug {
    let slug = slugify_words(title);
    IdeaSlug(if slug.len() >= 2 { slug } else { "idea".into() })
}

/// `2026-10-13 09:12`: local time to the minute, as log entries show it.
pub fn idea_log_time(date: &Zoned) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.year(),
        date.month(),
        date.day(),
        date.hour(),
        date.minute()
    )
}

/// `2026-10-13T09:12+02:00`: local time with its offset, for `created` and `updated`.
pub fn idea_timestamp(date: &Zoned) -> String {
    let offset = date.offset().seconds() / 60;
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}{sign}{:02}:{:02}",
        date.year(),
        date.month(),
        date.day(),
        date.hour(),
        date.minute(),
        abs / 60,
        abs % 60
    )
}

/// `^[a-z0-9][a-z0-9.-]{0,30}$`: who wrote a log entry, `human` or an agent's short name.
fn is_author(author: &str) -> bool {
    let bytes = author.as_bytes();
    (1..=31).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase() | bytes[0].is_ascii_digit()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'.' || *b == b'-')
}

/// `^[\p{L}\p{N}][\p{L}\p{N}_./-]{0,49}$`.
fn is_tag(tag: &str) -> bool {
    let mut chars = tag.chars();
    let first = chars.next().is_some_and(|c| c.is_alphanumeric());
    first
        && tag.chars().count() <= 50
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | '-'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdeaLogEntry {
    /// `YYYY-MM-DD HH:MM`, local time.
    pub at: String,
    pub author: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdeaChallenge {
    pub done: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Idea {
    pub title: String,
    pub status: IdeaStatus,
    pub product: Option<String>,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    pub created: Option<String>,
    pub updated: Option<String>,
    pub summary: String,
    /// Newest first, as in the file.
    pub log: Vec<IdeaLogEntry>,
    pub challenges: Vec<IdeaChallenge>,
    pub braindump: String,
}

// --- frontmatter ----------------------------------------------------------------------------

struct Split {
    front: Vec<String>,
    body: Vec<String>,
}

fn lines_of(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n")
        .split('\n')
        .map(String::from)
        .collect()
}

fn split(text: &str) -> Split {
    let lines = lines_of(text);
    if lines[0].trim() == "---"
        && let Some(end) = lines
            .iter()
            .skip(1)
            .position(|l| l.trim() == "---")
            .map(|i| i + 1)
    {
        return Split {
            front: lines[1..end].to_vec(),
            body: lines[end + 1..].to_vec(),
        };
    }
    Split {
        front: Vec::new(),
        body: lines,
    }
}

fn join(front: &[String], body: &[String]) -> String {
    let all: Vec<&str> = ["---"]
        .into_iter()
        .chain(front.iter().map(String::as_str))
        .chain(["---"])
        .chain(body.iter().map(String::as_str))
        .collect();
    format!("{}\n", all.join("\n").trim_end_matches('\n'))
}

fn field_index(front: &[String], key: &str) -> Option<usize> {
    front.iter().position(|l| {
        l.strip_prefix(key)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

fn field_value(front: &[String], key: &str) -> Option<String> {
    field_index(front, key).map(|i| front[i][key.len() + 1..].trim().to_string())
}

fn set_field(front: &[String], key: &str, value: &str) -> Vec<String> {
    let line = format!("{key}: {value}");
    match field_index(front, key) {
        None => front.iter().cloned().chain([line]).collect(),
        Some(at) => front
            .iter()
            .enumerate()
            .map(|(i, l)| if i == at { line.clone() } else { l.clone() })
            .collect(),
    }
}

fn unquote(value: &str) -> String {
    if let Some(inner) = value.strip_prefix('"') {
        if let Ok(s) = serde_json::from_str::<String>(value) {
            return s;
        }
        return inner.strip_suffix('"').unwrap_or(inner).to_string();
    }
    if value.len() > 1 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    value.to_string()
}

/// `[a, b]` on one line, or a block of `  - a` lines under an empty `key:`.
fn list_field(front: &[String], key: &str) -> Vec<String> {
    let Some(index) = field_index(front, key) else {
        return Vec::new();
    };
    let inline = front[index][key.len() + 1..].trim();
    if let Some(inner) = inline.strip_prefix('[') {
        let inner = inner.strip_suffix(']').unwrap_or(inner);
        return inner
            .split(',')
            .map(|item| unquote(item.trim()))
            .filter(|item| !item.is_empty())
            .collect();
    }
    let mut items = Vec::new();
    for line in &front[index + 1..] {
        match dash_item(line) {
            Some(item) => items.push(unquote(item.trim())),
            None => break,
        }
    }
    items
}

/// `^\s+-\s+(.+)$`: the text after the dash.
fn dash_item(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    if rest.len() == line.len() {
        return None;
    }
    let rest = rest.strip_prefix('-')?;
    group_after_space(rest)
}

/// `\s+(.+)$`, with the regex's backtracking: whitespace-only text keeps its last character.
fn group_after_space(rest: &str) -> Option<&str> {
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let trimmed = rest.trim_start();
    if !trimmed.is_empty() {
        return Some(trimmed);
    }
    let (at, _) = rest.char_indices().last()?;
    (at > 0).then(|| &rest[at..])
}

// --- sections -------------------------------------------------------------------------------

/// `^##\s+(.+?)\s*#*\s*$`: the section name of a `## Name` line.
fn section_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("##")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let first = rest.chars().next()?;
    let name = rest.trim_end().trim_end_matches('#').trim_end();
    Some(if name.is_empty() {
        first.to_string()
    } else {
        name.to_string()
    })
}

/// `^#{1,2}\s`.
fn is_heading(line: &str) -> bool {
    let after = line.strip_prefix("##").or_else(|| line.strip_prefix('#'));
    after.is_some_and(|rest| rest.starts_with(char::is_whitespace)) && !(line.starts_with("###"))
}

fn is_title_line(line: &str) -> bool {
    line.strip_prefix('#')
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_section_line(line: &str) -> bool {
    line.strip_prefix("##")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

struct Range {
    start: usize,
    end: usize,
}

fn find_section(body: &[String], name: &str) -> Option<Range> {
    let wanted = name.to_lowercase();
    let start = body
        .iter()
        .position(|l| section_name(l).is_some_and(|n| n.to_lowercase() == wanted))?;
    let mut end = start + 1;
    while end < body.len() && !is_heading(&body[end]) {
        end += 1;
    }
    Some(Range { start, end })
}

fn trim_blank(lines: &[String]) -> Vec<String> {
    let from = lines.iter().position(|l| !l.trim().is_empty());
    let Some(from) = from else {
        return Vec::new();
    };
    let to = lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .unwrap_or(from)
        + 1;
    lines[from..to].to_vec()
}

fn section_lines(body: &[String], name: &str) -> Vec<String> {
    find_section(body, name).map_or_else(Vec::new, |r| trim_blank(&body[r.start + 1..r.end]))
}

fn title_index(body: &[String]) -> Option<usize> {
    body.iter().position(|l| is_title_line(l))
}

/// Where the summary ends: the first `##` heading after the title.
fn first_section(body: &[String]) -> usize {
    let from = title_index(body).map_or(0, |i| i + 1);
    body.iter()
        .enumerate()
        .position(|(i, l)| i >= from && is_section_line(l))
        .unwrap_or(body.len())
}

/// Where a missing section is created.
#[derive(Clone, Copy)]
enum Place {
    AfterSummary,
    BeforeBraindump,
    End,
}

/// Replaces a section's content with `edit(content)`, creating the section where `place` says if
/// it is missing. A section is always written as heading, blank line, content, blank line.
fn edit_section(
    body: &[String],
    name: &str,
    place: Place,
    edit: impl FnOnce(Vec<String>) -> Vec<String>,
) -> Vec<String> {
    let block = |content: Vec<String>| -> Vec<String> {
        let mut out = vec![format!("## {name}"), String::new()];
        out.extend(trim_blank(&content));
        out.push(String::new());
        out
    };
    if let Some(range) = find_section(body, name) {
        let content = edit(trim_blank(&body[range.start + 1..range.end]));
        let mut out = body[..range.start].to_vec();
        out.extend(block(content));
        out.extend_from_slice(&body[range.end..]);
        return out;
    }
    let at = match place {
        Place::AfterSummary => first_section(body),
        Place::BeforeBraindump => find_section(body, "Braindump").map_or(body.len(), |r| r.start),
        Place::End => body.len(),
    };
    let mut before = body[..at].to_vec();
    while before.last().is_some_and(|l| l.trim().is_empty()) {
        before.pop();
    }
    before.push(String::new());
    before.extend(block(edit(Vec::new())));
    before.extend_from_slice(&body[at..]);
    before
}

// --- parse ----------------------------------------------------------------------------------

/// `^[-*]\s+(\d{4}-\d{2}-\d{2} \d{2}:\d{2})\s+[·|]\s+(.+?)\s+[·|]\s+(.+)$` on a trimmed line.
fn log_entry(line: &str) -> Option<IdeaLogEntry> {
    let rest = line.strip_prefix(['-', '*'])?;
    let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let at = rest.get(..16)?;
    let shape = at.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        10 => b == b' ',
        13 => b == b':',
        _ => b.is_ascii_digit(),
    });
    if !shape {
        return None;
    }
    let rest = after_separator(&rest[16..])?;
    // The author is lazy: the earliest end followed by a separator and some text.
    for (end, _) in rest.char_indices().skip(1) {
        if let Some(text) = after_separator(&rest[end..])
            && !text.is_empty()
        {
            return Some(IdeaLogEntry {
                at: at.to_string(),
                author: rest[..end].to_string(),
                text: text.to_string(),
            });
        }
    }
    None
}

/// `\s+[·|]\s+` and what follows.
fn after_separator(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(char::is_whitespace)?.trim_start();
    let rest = rest.strip_prefix(['·', '|'])?;
    group_after_space(rest)
}

/// `^[-*]\s+\[([ xX])\]\s+(.+)$` on a trimmed line.
fn challenge(line: &str) -> Option<IdeaChallenge> {
    let rest = line.strip_prefix(['-', '*'])?;
    let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let rest = rest.strip_prefix('[')?;
    let mark = rest
        .chars()
        .next()
        .filter(|c| matches!(c, ' ' | 'x' | 'X'))?;
    let rest = rest[1..].strip_prefix(']')?;
    Some(IdeaChallenge {
        done: mark != ' ',
        text: group_after_space(rest)?.to_string(),
    })
}

/// Reads an idea leniently: a hand-edited file still parses, an unknown status reads as `seed`.
pub fn parse_idea(text: &str) -> Idea {
    let Split { front, body } = split(text);
    let title_at = title_index(&body);
    let status = field_value(&front, "status").unwrap_or_default();
    let quoted = |key: &str| unquote(&field_value(&front, key).unwrap_or_default());
    let some = |s: String| (!s.is_empty()).then_some(s);
    let title = some(quoted("title"))
        .or_else(|| {
            title_at
                .map(|i| body[i][1..].trim().to_string())
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_else(|| "(untitled)".to_string());
    let summary_from = title_at.map_or(0, |i| i + 1);
    Idea {
        title,
        status: IdeaStatus::parse(&status).unwrap_or(IdeaStatus::Seed),
        product: some(quoted("product")),
        tags: list_field(&front, "tags"),
        links: list_field(&front, "links"),
        created: some(quoted("created")),
        updated: some(quoted("updated")),
        summary: trim_blank(&body[summary_from..first_section(&body)]).join("\n"),
        log: section_lines(&body, "Log")
            .iter()
            .filter_map(|l| log_entry(l.trim()))
            .collect(),
        challenges: section_lines(&body, "Challenges")
            .iter()
            .filter_map(|l| challenge(l.trim()))
            .collect(),
        braindump: section_lines(&body, "Braindump").join("\n"),
    }
}

// --- edits ----------------------------------------------------------------------------------

pub struct IdeaEdit {
    pub now: Zoned,
    /// `human`, or the agent's short name.
    pub author: String,
}

/// One line: newlines and runs of spaces collapse, so an entry can never break the list.
fn one_line(text: &str, what: &str) -> Result<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        bail!("The {what} is empty.");
    }
    Ok(line)
}

/// Braindump lines as stored: a line starting with `#` or `##` would end the section (or read as
/// the title), so it becomes a `###` heading. Deeper headings and all other text stay as typed.
fn braindump_lines(text: &str) -> Vec<String> {
    trim_blank(&lines_of(text))
        .into_iter()
        .map(|line| {
            if is_heading(&line) {
                let marks = line.bytes().take_while(|b| *b == b'#').count();
                format!("###{}", &line[marks..])
            } else {
                line
            }
        })
        .collect()
}

fn check_author(author: &str) -> Result<&str> {
    if !is_author(author) {
        bail!(
            "\"{author}\" is not an author name: use lowercase letters, digits, \".\" or \"-\", such as claude."
        );
    }
    Ok(author)
}

fn log_line(message: &str, edit: &IdeaEdit) -> Result<String> {
    Ok(format!(
        "- {} · {} · {}",
        idea_log_time(&edit.now),
        check_author(&edit.author)?,
        one_line(message, "log entry")?
    ))
}

/// Adds a log entry at the top of `## Log`.
pub fn log_idea(text: &str, message: &str, edit: &IdeaEdit) -> Result<String> {
    let doc = split(text);
    let front = set_field(&doc.front, "updated", &idea_timestamp(&edit.now));
    let line = log_line(message, edit)?;
    let body = edit_section(&doc.body, "Log", Place::AfterSummary, |content| {
        std::iter::once(line).chain(content).collect()
    });
    Ok(join(&front, &body))
}

fn touch(front: &[String], now: &Zoned) -> Vec<String> {
    set_field(front, "updated", &idea_timestamp(now))
}

/// Adds an open challenge at the end of `## Challenges`.
pub fn add_idea_challenge(text: &str, challenge: &str, now: &Zoned) -> Result<String> {
    let line = format!("- [ ] {}", one_line(challenge, "challenge")?);
    let doc = split(text);
    let front = touch(&doc.front, now);
    let body = edit_section(&doc.body, "Challenges", Place::BeforeBraindump, |content| {
        content.into_iter().chain([line]).collect()
    });
    Ok(join(&front, &body))
}

/// Appends text at the end of `## Braindump`, under what is already there.
pub fn append_idea_braindump(text: &str, addition: &str, now: &Zoned) -> Result<String> {
    let lines = braindump_lines(addition);
    if lines.is_empty() {
        bail!("The braindump text is empty.");
    }
    let doc = split(text);
    let front = touch(&doc.front, now);
    let body = edit_section(&doc.body, "Braindump", Place::End, |content| {
        if content.is_empty() {
            lines
        } else {
            content
                .into_iter()
                .chain([String::new()])
                .chain(lines)
                .collect()
        }
    });
    Ok(join(&front, &body))
}

/// Replaces the summary under the title: the one part that is rewritten instead of added to.
pub fn set_idea_summary(text: &str, summary: &str, now: &Zoned) -> Result<String> {
    let lines = trim_blank(&lines_of(summary));
    if lines.is_empty() {
        bail!("The summary is empty.");
    }
    let doc = split(text);
    let front = touch(&doc.front, now);
    let title_at = title_index(&doc.body);
    let end = first_section(&doc.body);
    let mut body: Vec<String> = title_at.map_or_else(Vec::new, |i| doc.body[..=i].to_vec());
    body.push(String::new());
    body.extend(lines);
    body.push(String::new());
    body.extend_from_slice(&doc.body[end..]);
    Ok(join(&front, &body))
}

/// Changes the status and logs the change, with the reason if there is one.
pub fn set_idea_status(
    text: &str,
    status: IdeaStatus,
    reason: Option<&str>,
    edit: &IdeaEdit,
) -> Result<String> {
    let doc = split(text);
    let from = parse_idea(text).status;
    if from == status {
        bail!("The idea is already {}.", status.as_str());
    }
    let reason = match reason.filter(|r| !r.trim().is_empty()) {
        Some(r) => format!(" {}", one_line(r, "reason")?),
        None => String::new(),
    };
    let line = log_line(
        &format!("Status {} → {}.{reason}", from.as_str(), status.as_str()),
        edit,
    )?;
    let front = set_field(&touch(&doc.front, &edit.now), "status", status.as_str());
    let body = edit_section(&doc.body, "Log", Place::AfterSummary, |content| {
        std::iter::once(line).chain(content).collect()
    });
    Ok(join(&front, &body))
}

#[derive(Clone, Debug, Default)]
pub struct NewIdea {
    pub title: String,
    /// Defaults to the slug of the title.
    pub slug: Option<String>,
    pub status: Option<IdeaStatus>,
    pub product: Option<String>,
    pub tags: Vec<String>,
    pub summary: Option<String>,
    /// The raw thought, kept as the braindump.
    pub braindump: Option<String>,
    /// What the first log entry says; defaults to `Created.`
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewIdeaFile {
    pub slug: IdeaSlug,
    pub path: String,
    pub content: String,
}

/// A new idea file. The caller writes it create-only, so an existing slug is never overwritten.
pub fn new_idea(input: &NewIdea, edit: &IdeaEdit) -> Result<NewIdeaFile> {
    let title = one_line(&input.title, "title")?;
    let slug = match &input.slug {
        None => slugify_idea_title(&title),
        Some(given) => match as_idea_slug(given) {
            Some(slug) => slug,
            None => bail!(
                "\"{given}\" is not a slug: use 2–40 lowercase letters, digits and \"-\", starting with a letter or digit."
            ),
        },
    };
    let tags: Vec<&str> = input
        .tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    if let Some(bad) = tags.iter().find(|t| !is_tag(t)) {
        bail!("\"{bad}\" is not a tag: use letters, digits, \"_\", \".\", \"/\", \"-\".");
    }
    let stamp = idea_timestamp(&edit.now);
    let mut front = vec![
        format!("title: {}", serde_json::to_string(&title)?),
        format!(
            "status: {}",
            input.status.unwrap_or(IdeaStatus::Seed).as_str()
        ),
    ];
    if let Some(product) = input.product.as_deref().filter(|p| !p.trim().is_empty()) {
        front.push(format!("product: {}", one_line(product, "product")?));
    }
    if !tags.is_empty() {
        front.push(format!("tags: [{}]", tags.join(", ")));
    }
    front.push(format!("created: {stamp}"));
    front.push(format!("updated: {stamp}"));
    let summary = trim_blank(
        &input
            .summary
            .as_deref()
            .unwrap_or_default()
            .split('\n')
            .map(String::from)
            .collect::<Vec<_>>(),
    );
    let braindump = braindump_lines(input.braindump.as_deref().unwrap_or_default());
    let note = input
        .note
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or("Created.");
    let mut body = vec![String::new(), format!("# {title}"), String::new()];
    if !summary.is_empty() {
        body.extend(summary);
        body.push(String::new());
    }
    body.extend([
        "## Log".to_string(),
        String::new(),
        log_line(note, edit)?,
        String::new(),
    ]);
    if !braindump.is_empty() {
        body.extend(["## Braindump".to_string(), String::new()]);
        body.extend(braindump);
        body.push(String::new());
    }
    Ok(NewIdeaFile {
        path: idea_path(&slug),
        slug,
        content: join(&front, &body),
    })
}

// --- hand-off -------------------------------------------------------------------------------

/// What a chat app that cannot write to the repo hands over: a fenced `kh-idea` block of
/// `key: value` lines, pasted into `kh idea import` or the console's quick idea box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdeaHandoff {
    /// An existing slug, or absent for a new idea.
    pub slug: Option<String>,
    pub title: Option<String>,
    pub status: Option<IdeaStatus>,
    pub product: Option<String>,
    pub tags: Vec<String>,
    pub summary: Option<String>,
    pub log: Option<String>,
    pub challenges: Vec<String>,
    pub braindump: Option<String>,
}

const HANDOFF_KEYS: [&str; 9] = [
    "slug",
    "title",
    "status",
    "product",
    "tags",
    "summary",
    "log",
    "challenges",
    "braindump",
];

/// `^([a-z]+):\s*(.*)$` with a known key.
fn handoff_field(raw: &str) -> Option<(&str, &str)> {
    let (key, value) = raw.split_once(':')?;
    (HANDOFF_KEYS.contains(&key)).then_some((key, value.trim()))
}

/// `^\s*-\s+(.+)$`: the text of a list item.
fn list_item(raw: &str) -> Option<&str> {
    group_after_space(raw.trim_start().strip_prefix('-')?)
}

fn parse_handoff_body(block: &str) -> Result<IdeaHandoff> {
    let mut h = IdeaHandoff::default();
    let mut key: Option<&str> = None;
    for raw in block.split('\n') {
        if let Some((k, value)) = handoff_field(raw) {
            key = Some(k);
            if value.is_empty() || value == "|" {
                continue;
            }
            match k {
                "tags" => h.tags = list_field(&[format!("tags: {value}")], "tags"),
                "challenges" => h.challenges.push(unquote(value)),
                "status" => {
                    h.status =
                        Some(IdeaStatus::parse(value).ok_or_else(|| {
                            anyhow::anyhow!("\"{value}\" is not an idea status.")
                        })?);
                }
                "slug" => {
                    if value != "new" {
                        h.slug = Some(value.to_string());
                    }
                }
                "title" => h.title = Some(unquote(value)),
                "product" => h.product = Some(unquote(value)),
                "summary" => h.summary = Some(unquote(value)),
                "log" => h.log = Some(unquote(value)),
                _ => h.braindump = Some(unquote(value)),
            }
            continue;
        }
        // Continuation lines: list items, or more text for a multi-line field.
        let item = list_item(raw);
        match (key, item) {
            (Some("challenges"), Some(i)) => h.challenges.push(unquote(i.trim())),
            (Some("tags"), Some(i)) => h.tags.push(unquote(i.trim())),
            (Some(k @ ("summary" | "braindump" | "log")), _) => {
                let line = raw.strip_prefix("  ").unwrap_or(raw);
                let slot = match k {
                    "summary" => &mut h.summary,
                    "braindump" => &mut h.braindump,
                    _ => &mut h.log,
                };
                *slot = Some(match slot.take() {
                    None => line.to_string(),
                    Some(prev) => format!("{prev}\n{line}"),
                });
            }
            _ => {}
        }
    }
    for slot in [&mut h.summary, &mut h.braindump, &mut h.log] {
        *slot = slot
            .take()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
    Ok(h)
}

/// Every `kh-idea` block in a pasted text; a paste of a bare block body counts as one block.
pub fn parse_idea_handoffs(text: &str) -> Result<Vec<IdeaHandoff>> {
    let text = text.replace("\r\n", "\n");
    let mut blocks: Vec<&str> = Vec::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("```kh-idea") {
        let after = &rest[at + "```kh-idea".len()..];
        let Some(nl) = after.find('\n') else { break };
        let body = &after[nl + 1..];
        let Some(end) = body.find("```") else { break };
        blocks.push(&body[..end]);
        rest = &body[end + 3..];
    }
    let bare = text
        .split('\n')
        .any(|l| l.starts_with("slug:") || l.starts_with("title:"));
    if blocks.is_empty() && bare {
        blocks.push(&text);
    }
    blocks.into_iter().map(parse_handoff_body).collect()
}

/// Applies a hand-off to an idea's text, or creates the idea when `existing` is `None`. The log
/// entry is the hand-off's own `log`, or "Imported." for a new idea with none.
pub fn apply_idea_handoff(
    existing: Option<&str>,
    h: &IdeaHandoff,
    edit: &IdeaEdit,
) -> Result<NewIdeaFile> {
    let Some(existing) = existing else {
        let Some(title) = &h.title else {
            bail!("A new idea needs a title.");
        };
        let mut file = new_idea(
            &NewIdea {
                title: title.clone(),
                slug: h.slug.clone(),
                status: h.status,
                product: h.product.clone(),
                tags: h.tags.clone(),
                summary: h.summary.clone(),
                braindump: h.braindump.clone(),
                note: Some(h.log.clone().unwrap_or_else(|| "Imported.".into())),
            },
            edit,
        )?;
        for challenge in &h.challenges {
            file.content = add_idea_challenge(&file.content, challenge, &edit.now)?;
        }
        return Ok(file);
    };
    let Some(slug) = h.slug.as_deref().and_then(as_idea_slug) else {
        bail!("A hand-off for an existing idea needs its slug.");
    };
    let mut content = existing.to_string();
    if let Some(summary) = &h.summary {
        content = set_idea_summary(&content, summary, &edit.now)?;
    }
    for challenge in &h.challenges {
        content = add_idea_challenge(&content, challenge, &edit.now)?;
    }
    if let Some(braindump) = &h.braindump {
        content = append_idea_braindump(&content, braindump, &edit.now)?;
    }
    if let Some(status) = h.status
        && status != parse_idea(&content).status
    {
        content = set_idea_status(&content, status, None, edit)?;
    }
    if let Some(log) = &h.log {
        content = log_idea(&content, log, edit)?;
    }
    if content == existing {
        bail!("The hand-off for {} changes nothing.", slug.as_str());
    }
    Ok(NewIdeaFile {
        path: idea_path(&slug),
        slug,
        content,
    })
}

// --- activity -------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdeaActivityLevel {
    Hot,
    Warm,
    Cool,
    Dormant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdeaActivity {
    /// ms since epoch of the newest log entry or `updated`, whichever is later; `None` if neither.
    pub last_at: Option<i64>,
    /// Log entries in the last 30 days.
    pub recent: usize,
    pub total: usize,
    /// hot: within 7 days; warm: 30; cool: 90; dormant: older or never.
    pub level: IdeaActivityLevel,
}

const DAY: i64 = 86_400_000;
pub const IDEA_RECENT_DAYS: i64 = 30;

/// A log entry's `at` as ms since epoch in `zone`, or `None` if it is not `YYYY-MM-DD HH:MM`.
pub fn idea_log_entry_time(at: &str, zone: &jiff::tz::TimeZone) -> Option<i64> {
    let b = at.as_bytes();
    let shape = b.len() == 16
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    if !shape {
        return None;
    }
    let n = |r: std::ops::Range<usize>| at[r].parse::<i16>().ok();
    let civil = jiff::civil::DateTime::new(
        n(0..4)?,
        n(5..7)? as i8,
        n(8..10)? as i8,
        n(11..13)? as i8,
        n(14..16)? as i8,
        0,
        0,
    )
    .ok()?;
    Some(zone.to_zoned(civil).ok()?.timestamp().as_millisecond())
}

pub fn idea_activity(idea: &Idea, now: &Zoned) -> IdeaActivity {
    let zone = now.time_zone();
    let times: Vec<i64> = idea
        .log
        .iter()
        .filter_map(|entry| idea_log_entry_time(&entry.at, zone))
        .collect();
    let updated = idea
        .updated
        .as_deref()
        .and_then(|u| u.parse::<jiff::Timestamp>().ok())
        .map(|t| t.as_millisecond());
    let last_at = times.iter().copied().chain(updated).max();
    let now_ms = now.timestamp().as_millisecond();
    let since = now_ms - IDEA_RECENT_DAYS * DAY;
    let level = match last_at.map(|t| now_ms - t) {
        Some(age) if age <= 7 * DAY => IdeaActivityLevel::Hot,
        Some(age) if age <= 30 * DAY => IdeaActivityLevel::Warm,
        Some(age) if age <= 90 * DAY => IdeaActivityLevel::Cool,
        _ => IdeaActivityLevel::Dormant,
    };
    IdeaActivity {
        last_at,
        recent: times.iter().filter(|t| **t >= since).count(),
        total: idea.log.len(),
        level,
    }
}

// --- finding --------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct IdeaRef {
    pub slug: IdeaSlug,
    pub idea: Idea,
}

/// Ideas that match a few words, best first: an exact slug wins, then the number of words found
/// in the slug, title, product and tags. Used to resolve "add this to the palette idea".
pub fn find_ideas<'a>(ideas: &'a [IdeaRef], query: &str) -> Vec<&'a IdeaRef> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut scored: Vec<(&IdeaRef, usize)> = ideas
        .iter()
        .filter_map(|r| {
            if r.slug.as_str() == q {
                return Some((r, 1000));
            }
            let mut hay = vec![r.slug.as_str(), r.idea.title.as_str()];
            hay.push(r.idea.product.as_deref().unwrap_or(""));
            hay.extend(r.idea.tags.iter().map(String::as_str));
            let hay = hay.join(" ").to_lowercase();
            let score = words.iter().filter(|w| hay.contains(**w)).count();
            let score = if score == words.len() {
                score + 10
            } else {
                score
            };
            (score > 0).then_some((r, score))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.slug.as_str().cmp(b.0.slug.as_str()))
    });
    scored.into_iter().map(|(r, _)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Zoned;
    use jiff::civil::date;
    use jiff::tz::{TimeZone, offset};

    fn at(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> Zoned {
        date(y, mo, d)
            .at(h, mi, 0, 0)
            .to_zoned(TimeZone::fixed(offset(2)))
            .unwrap()
    }

    fn now() -> Zoned {
        at(2026, 10, 15, 8, 5)
    }

    fn edit(author: &str) -> IdeaEdit {
        IdeaEdit {
            now: now(),
            author: author.to_string(),
        }
    }

    /// Stands in for REF `fixtures/ideas/palette-sync.md` (the fixtures folder is not in the
    /// reference copy): same shape, dates chosen for the activity levels below.
    const SAMPLE: &str = "---
title: Offline sync for the desktop palette
status: exploring
product: kaihuman
tags: [sync, \"desktop\"]
links:
  - https://example.com/a
  - 'https://example.com/b'
created: 2026-09-28T11:15+02:00
updated: 2026-10-14T09:30+02:00
---

# Offline sync for the desktop palette

Make the desktop palette work offline.

## Log

- 2026-10-14 09:30 · claude · Compared CRDTs and a queue.
- 2026-10-05 18:02 | human | Asked about battery.
- 2026-09-28 11:15 · human · Created.

## Challenges

- [x] Works offline?
- [ ] Battery use

## Braindump

first thought

second thought
";

    fn slug(s: &str) -> IdeaSlug {
        as_idea_slug(s).unwrap()
    }

    #[test]
    fn names_an_idea_by_its_slug_and_reads_the_slug_back() {
        let path = idea_path(&slug("palette-sync"));
        assert_eq!(path, ".kh/ideas/palette-sync.md");
        assert_eq!(idea_slug_of(&path).unwrap().as_str(), "palette-sync");
    }

    #[test]
    fn refuses_every_other_path() {
        let long = format!(".kh/ideas/{}.md", "a".repeat(41));
        for path in [
            ".kh/ideas/../dump.md",
            ".kh/ideas/Palette.md",
            ".kh/ideas/a.md",
            ".kh/ideas/-x.md",
            ".kh/ideas/x.txt",
            ".kh/ideas/archive/old-idea.md",
            long.as_str(),
            ".kh/raw/palette-sync.md",
            "/.kh/ideas/palette-sync.md",
            ".kh/ideas/palette-sync.md\n",
        ] {
            assert!(idea_slug_of(path).is_none(), "{path:?}");
        }
    }

    #[test]
    fn checks_slugs() {
        assert_eq!(as_idea_slug("ok").unwrap().as_str(), "ok");
        assert!(as_idea_slug("a").is_none());
        assert!(as_idea_slug("Has Space").is_none());
        assert!(as_idea_slug(&"a".repeat(40)).is_some());
        assert!(as_idea_slug(&"a".repeat(41)).is_none());
    }

    #[test]
    fn slugify_joins_words_with_dashes_and_drops_accents() {
        assert_eq!(
            slugify_idea_title("Offline sync: the Désktop palette!").as_str(),
            "offline-sync-the-desktop-palette"
        );
        assert_eq!(
            slugify_words("Crème Brûlée ﬁnal ＡＢ"),
            "creme-brulee-final-ab"
        );
        // Pre-composed and decomposed forms agree.
        assert_eq!(slugify_words("Cafe\u{301} Zoë"), "cafe-zoe");
    }

    #[test]
    fn slugify_cuts_at_a_word_end_within_40_characters() {
        let slug = slugify_idea_title("one two three four five six seven eight nine ten eleven");
        assert_eq!(slug.as_str(), "one-two-three-four-five-six-seven-eight");
        assert!(slug.as_str().len() <= 40);
        // One long word is cut inside the word.
        assert_eq!(slugify_words(&"w".repeat(60)), "w".repeat(40));
    }

    #[test]
    fn slugify_falls_back_to_idea_when_nothing_usable_is_left() {
        assert_eq!(slugify_idea_title("!!!").as_str(), "idea");
        assert_eq!(slugify_idea_title("x").as_str(), "idea");
    }

    #[test]
    fn formats_log_time_and_iso_time_with_offset() {
        assert_eq!(idea_log_time(&now()), "2026-10-15 08:05");
        assert_eq!(idea_timestamp(&now()), "2026-10-15T08:05+02:00");
        let west = date(2026, 1, 2)
            .at(23, 59, 0, 0)
            .to_zoned(TimeZone::fixed(offset(-5)))
            .unwrap();
        assert_eq!(idea_timestamp(&west), "2026-01-02T23:59-05:00");
        assert_eq!(
            idea_timestamp(&now()).parse::<jiff::Timestamp>().unwrap(),
            now().timestamp()
        );
    }

    #[test]
    fn parses_the_sample() {
        let idea = parse_idea(SAMPLE);
        assert_eq!(idea.title, "Offline sync for the desktop palette");
        assert_eq!(idea.status, IdeaStatus::Exploring);
        assert_eq!(idea.product.as_deref(), Some("kaihuman"));
        assert_eq!(idea.tags, ["sync", "desktop"]);
        assert_eq!(
            idea.links,
            ["https://example.com/a", "https://example.com/b"]
        );
        assert_eq!(idea.created.as_deref(), Some("2026-09-28T11:15+02:00"));
        assert_eq!(idea.updated.as_deref(), Some("2026-10-14T09:30+02:00"));
        assert_eq!(idea.summary, "Make the desktop palette work offline.");
        assert_eq!(idea.log.len(), 3);
        assert_eq!(
            idea.log[1],
            IdeaLogEntry {
                at: "2026-10-05 18:02".into(),
                author: "human".into(),
                text: "Asked about battery.".into()
            }
        );
        assert_eq!(
            idea.challenges,
            [
                IdeaChallenge {
                    done: true,
                    text: "Works offline?".into()
                },
                IdeaChallenge {
                    done: false,
                    text: "Battery use".into()
                }
            ]
        );
        assert_eq!(idea.braindump, "first thought\n\nsecond thought");
    }

    #[test]
    fn parsing_is_lenient_with_hand_written_files() {
        let idea = parse_idea("# Just a title\n\nSome words.\n");
        assert_eq!(idea.title, "Just a title");
        assert_eq!(idea.status, IdeaStatus::Seed);
        assert_eq!(idea.summary, "Some words.");
        assert!(idea.log.is_empty());
        assert!(idea.tags.is_empty());
        assert_eq!(
            parse_idea("---\nstatus: wild\n---\n").status,
            IdeaStatus::Seed
        );
        assert_eq!(parse_idea("").title, "(untitled)");
        assert_eq!(
            parse_idea("---\r\ntitle: \"A \\\"b\\\"\"\r\n---\r\n").title,
            "A \"b\""
        );
        assert_eq!(parse_idea("---\ntitle: 'it''s'\n---\n").title, "it's");
        assert_eq!(parse_idea("---\ntitle: \"open\n---\n").title, "open");
    }

    #[test]
    fn new_idea_writes_frontmatter_title_first_log_entry_and_braindump() {
        let made = new_idea(
            &NewIdea {
                title: "Voice capture: on Android".into(),
                product: Some("kaihuman".into()),
                tags: vec!["mobile".into()],
                braindump: Some("hold a key\nand talk".into()),
                ..NewIdea::default()
            },
            &edit("human"),
        )
        .unwrap();
        assert_eq!(made.slug.as_str(), "voice-capture-on-android");
        assert_eq!(made.path, ".kh/ideas/voice-capture-on-android.md");
        let stamp = idea_timestamp(&now());
        let want = [
            "---",
            "title: \"Voice capture: on Android\"",
            "status: seed",
            "product: kaihuman",
            "tags: [mobile]",
            &format!("created: {stamp}"),
            &format!("updated: {stamp}"),
            "---",
            "",
            "# Voice capture: on Android",
            "",
            "## Log",
            "",
            "- 2026-10-15 08:05 · human · Created.",
            "",
            "## Braindump",
            "",
            "hold a key",
            "and talk",
            "",
        ]
        .join("\n");
        assert_eq!(made.content, want);
        assert_eq!(parse_idea(&made.content).title, "Voice capture: on Android");
    }

    #[test]
    fn new_idea_refuses_a_bad_slug_tag_or_author() {
        let title = |t: &str| NewIdea {
            title: t.into(),
            ..NewIdea::default()
        };
        let err = |r: anyhow::Result<NewIdeaFile>| r.unwrap_err().to_string();
        let bad_slug = NewIdea {
            slug: Some("Bad Slug".into()),
            ..title("x")
        };
        assert!(err(new_idea(&bad_slug, &edit("claude"))).contains("not a slug"));
        let bad_tag = NewIdea {
            tags: vec!["a,b".into()],
            ..title("x")
        };
        assert!(err(new_idea(&bad_tag, &edit("claude"))).contains("not a tag"));
        assert!(err(new_idea(&title("x"), &edit("Claude Code"))).contains("author"));
        assert!(err(new_idea(&title("  "), &edit("claude"))).contains("empty"));
    }

    #[test]
    fn new_idea_keeps_headings_of_braindump_text_inside_the_section() {
        let typed = "# My idea\n\n## Why\nbecause\n### Deeper";
        let made = new_idea(
            &NewIdea {
                title: "My idea".into(),
                braindump: Some(typed.into()),
                ..NewIdea::default()
            },
            &edit("claude"),
        )
        .unwrap();
        let idea = parse_idea(&made.content);
        assert_eq!(
            idea.braindump,
            "### My idea\n\n### Why\nbecause\n### Deeper"
        );
        assert_eq!(idea.title, "My idea");
    }

    #[test]
    fn new_idea_puts_summary_and_note_in() {
        let made = new_idea(
            &NewIdea {
                title: "T1".into(),
                summary: Some("\nOne.\nTwo.\n\n".into()),
                note: Some("Promoted\nfrom a braindump.".into()),
                status: Some(IdeaStatus::Parked),
                ..NewIdea::default()
            },
            &edit("human"),
        )
        .unwrap();
        let idea = parse_idea(&made.content);
        assert_eq!(idea.summary, "One.\nTwo.");
        assert_eq!(idea.log[0].text, "Promoted from a braindump.");
        assert_eq!(idea.status, IdeaStatus::Parked);
    }

    #[test]
    fn logs_at_the_top_and_touches_updated() {
        let next = log_idea(SAMPLE, "Tried a queue.\nIt works.", &edit("claude")).unwrap();
        let idea = parse_idea(&next);
        assert_eq!(
            idea.log[0],
            IdeaLogEntry {
                at: "2026-10-15 08:05".into(),
                author: "claude".into(),
                text: "Tried a queue. It works.".into()
            }
        );
        assert_eq!(idea.log.len(), 4);
        assert_eq!(idea.updated.unwrap(), idea_timestamp(&now()));
        // Everything it does not own stays as it was.
        assert_eq!(idea.braindump, parse_idea(SAMPLE).braindump);
        assert_eq!(
            next.split("## Challenges").nth(1),
            SAMPLE.split("## Challenges").nth(1)
        );
    }

    #[test]
    fn creates_the_log_after_the_summary_when_there_is_none() {
        let next = log_idea(
            "# T\n\nSummary.\n\n## Braindump\n\nraw\n",
            "First.",
            &edit("claude"),
        )
        .unwrap();
        assert!(next.contains(
            "Summary.\n\n## Log\n\n- 2026-10-15 08:05 · claude · First.\n\n## Braindump"
        ));
        // No frontmatter: one is created with `updated`.
        assert!(next.starts_with("---\nupdated: 2026-10-15T08:05+02:00\n---\n# T"));
    }

    #[test]
    fn log_refuses_an_empty_message_and_a_bad_author() {
        assert!(
            log_idea(SAMPLE, " \n ", &edit("claude"))
                .unwrap_err()
                .to_string()
                .contains("empty")
        );
        assert!(log_idea(SAMPLE, "x", &edit("Claude")).is_err());
    }

    #[test]
    fn adds_a_challenge_at_the_end_before_the_braindump_if_new() {
        let next = add_idea_challenge(SAMPLE, "Battery?", &now()).unwrap();
        assert_eq!(
            parse_idea(&next).challenges.last().unwrap(),
            &IdeaChallenge {
                done: false,
                text: "Battery?".into()
            }
        );
        let fresh = add_idea_challenge("# T\n\n## Braindump\n\nraw\n", "Why?", &now()).unwrap();
        assert!(fresh.find("## Challenges").unwrap() < fresh.find("## Braindump").unwrap());
    }

    #[test]
    fn appends_to_the_braindump_without_changing_what_is_there() {
        let next = append_idea_braindump(SAMPLE, "And sync on wake.", &now()).unwrap();
        assert_eq!(
            parse_idea(&next).braindump,
            format!("{}\n\nAnd sync on wake.", parse_idea(SAMPLE).braindump)
        );
        assert!(
            append_idea_braindump("# T\n", "raw", &now())
                .unwrap()
                .ends_with("## Braindump\n\nraw\n")
        );
        assert!(append_idea_braindump(SAMPLE, " \n", &now()).is_err());
    }

    #[test]
    fn appended_braindump_headings_stay_inside_the_section() {
        let next = append_idea_braindump(SAMPLE, "## Later\nmore", &now()).unwrap();
        assert!(parse_idea(&next).braindump.ends_with("### Later\nmore"));
    }

    #[test]
    fn replaces_only_the_summary() {
        let next = set_idea_summary(SAMPLE, "Queue writes; no CRDT.", &now()).unwrap();
        assert_eq!(parse_idea(&next).summary, "Queue writes; no CRDT.");
        assert_eq!(parse_idea(&next).log, parse_idea(SAMPLE).log);
    }

    #[test]
    fn changes_the_status_and_logs_it() {
        let e = edit("claude");
        let next =
            set_idea_status(SAMPLE, IdeaStatus::Committed, Some("Small enough."), &e).unwrap();
        let idea = parse_idea(&next);
        assert_eq!(idea.status, IdeaStatus::Committed);
        assert_eq!(
            idea.log[0].text,
            "Status exploring → committed. Small enough."
        );
        let err = set_idea_status(SAMPLE, IdeaStatus::Exploring, None, &e).unwrap_err();
        assert!(err.to_string().contains("already"));
    }

    const PASTED: &str = "Here is the summary of our chat:\n\n```kh-idea\nslug: new\ntitle: Ideas tools in kb-mcp\nproduct: kaihuman\ntags: [mcp, ideas]\nlog: Compared CLI vs MCP; MCP for Claude Desktop.\nchallenges:\n  - Needs the clone to be fresh\n  - Who pushes?\nsummary: |\n  Claude Desktop reads and writes ideas\n  through kb-mcp.\n```";

    #[test]
    fn reads_every_handoff_block() {
        assert_eq!(
            parse_idea_handoffs(PASTED).unwrap(),
            vec![IdeaHandoff {
                title: Some("Ideas tools in kb-mcp".into()),
                product: Some("kaihuman".into()),
                tags: vec!["mcp".into(), "ideas".into()],
                log: Some("Compared CLI vs MCP; MCP for Claude Desktop.".into()),
                challenges: vec!["Needs the clone to be fresh".into(), "Who pushes?".into()],
                summary: Some("Claude Desktop reads and writes ideas\nthrough kb-mcp.".into()),
                ..IdeaHandoff::default()
            }]
        );
        assert!(parse_idea_handoffs("no block here").unwrap().is_empty());
        assert_eq!(
            parse_idea_handoffs("title: Bare").unwrap(),
            vec![IdeaHandoff {
                title: Some("Bare".into()),
                ..IdeaHandoff::default()
            }]
        );
    }

    #[test]
    fn creates_a_new_idea_from_a_handoff() {
        let h = parse_idea_handoffs(PASTED).unwrap().remove(0);
        let file = apply_idea_handoff(None, &h, &edit("claude.ai")).unwrap();
        assert_eq!(file.slug.as_str(), "ideas-tools-in-kb-mcp");
        let idea = parse_idea(&file.content);
        assert_eq!(
            idea.log,
            vec![IdeaLogEntry {
                at: "2026-10-15 08:05".into(),
                author: "claude.ai".into(),
                text: "Compared CLI vs MCP; MCP for Claude Desktop.".into()
            }]
        );
        let texts: Vec<_> = idea.challenges.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["Needs the clone to be fresh", "Who pushes?"]);
        assert_eq!(
            idea.summary,
            "Claude Desktop reads and writes ideas\nthrough kb-mcp."
        );
    }

    #[test]
    fn updates_an_existing_idea_and_refuses_a_noop() {
        let h = IdeaHandoff {
            slug: Some("palette-sync".into()),
            status: Some(IdeaStatus::Parked),
            log: Some("Not now.".into()),
            ..IdeaHandoff::default()
        };
        let next = apply_idea_handoff(Some(SAMPLE), &h, &edit("gemini")).unwrap();
        let idea = parse_idea(&next.content);
        assert_eq!(idea.status, IdeaStatus::Parked);
        let texts: Vec<_> = idea.log.iter().take(2).map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["Not now.", "Status exploring → parked."]);
        let noop = IdeaHandoff {
            slug: Some("palette-sync".into()),
            ..IdeaHandoff::default()
        };
        let err = apply_idea_handoff(Some(SAMPLE), &noop, &edit("claude")).unwrap_err();
        assert!(err.to_string().contains("changes nothing"));
        let err =
            apply_idea_handoff(Some(SAMPLE), &IdeaHandoff::default(), &edit("claude")).unwrap_err();
        assert!(err.to_string().contains("slug"));
    }

    #[test]
    fn refuses_an_unknown_handoff_status() {
        let err = parse_idea_handoffs("```kh-idea\nstatus: done\n```").unwrap_err();
        assert!(err.to_string().contains("status"));
    }

    #[test]
    fn grades_activity() {
        let idea = parse_idea(SAMPLE);
        let a = idea_activity(&idea, &at(2026, 10, 20, 0, 0));
        assert_eq!((a.total, a.recent, a.level), (3, 3, IdeaActivityLevel::Hot));
        assert_eq!(
            a.last_at,
            Some(
                "2026-10-14T09:30+02:00"
                    .parse::<jiff::Timestamp>()
                    .unwrap()
                    .as_millisecond()
            )
        );
        let level = |y, mo, d| idea_activity(&idea, &at(y, mo, d, 0, 0)).level;
        assert_eq!(level(2026, 11, 1), IdeaActivityLevel::Warm);
        assert_eq!(level(2026, 12, 1), IdeaActivityLevel::Cool);
        let far = idea_activity(&idea, &at(2027, 7, 1, 0, 0));
        assert_eq!((far.level, far.recent), (IdeaActivityLevel::Dormant, 0));
    }

    #[test]
    fn is_dormant_with_no_dates_at_all() {
        assert_eq!(
            idea_activity(&parse_idea("# T\n"), &now()),
            IdeaActivity {
                last_at: None,
                recent: 0,
                total: 0,
                level: IdeaActivityLevel::Dormant
            }
        );
    }

    #[test]
    fn open_statuses_are_the_ones_an_idea_can_move_on_from() {
        assert_eq!(
            OPEN_IDEA_STATUSES,
            [
                IdeaStatus::Seed,
                IdeaStatus::Exploring,
                IdeaStatus::Committed
            ]
        );
        assert_eq!(IdeaStatus::parse("shipped"), Some(IdeaStatus::Shipped));
        assert_eq!(IdeaStatus::parse("done"), None);
    }

    #[test]
    fn finds_ideas_exact_slug_first_then_every_word() {
        let refs = [
            IdeaRef {
                slug: slug("palette-sync"),
                idea: parse_idea(SAMPLE),
            },
            IdeaRef {
                slug: slug("voice-capture"),
                idea: parse_idea("# Voice capture on Android\n"),
            },
            IdeaRef {
                slug: slug("sync"),
                idea: parse_idea("# Something\n"),
            },
        ];
        let found = |q: &str| -> Vec<String> {
            find_ideas(&refs, q)
                .iter()
                .map(|r| r.slug.as_str().to_string())
                .collect()
        };
        assert_eq!(found("sync"), ["sync", "palette-sync"]);
        assert_eq!(found("offline palette"), ["palette-sync"]);
        assert_eq!(found("android voice"), ["voice-capture"]);
        assert!(found("  ").is_empty());
    }
}
