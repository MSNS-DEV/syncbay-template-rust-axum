//! Paste domain rules: input validation, expiry options and the availability state machine.

use time::{Duration, OffsetDateTime};

/// Maximum paste size: 512 KiB of UTF-8.
pub const MAX_CONTENT_BYTES: usize = 512 * 1024;
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_PASSWORD_CHARS: usize = 128;
/// Burned and expired pastes stay as content-free tombstones this long (answering 410), then go.
pub const TOMBSTONE_DAYS: i64 = 7;

/// Language labels offered in the UI and accepted by the API. Labels only: no highlighting.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("text", "Plain text"),
    ("bash", "Bash / Shell"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("css", "CSS"),
    ("diff", "Diff"),
    ("go", "Go"),
    ("html", "HTML"),
    ("java", "Java"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("markdown", "Markdown"),
    ("php", "PHP"),
    ("python", "Python"),
    ("ruby", "Ruby"),
    ("rust", "Rust"),
    ("sql", "SQL"),
    ("toml", "TOML"),
    ("typescript", "TypeScript"),
    ("yaml", "YAML"),
];

pub fn language_name(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, n)| *n)
        .unwrap_or("Plain text")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expiry {
    TenMinutes,
    OneHour,
    OneDay,
    OneWeek,
    Never,
}

impl Expiry {
    pub const ALL: [Expiry; 5] = [
        Expiry::TenMinutes,
        Expiry::OneHour,
        Expiry::OneDay,
        Expiry::OneWeek,
        Expiry::Never,
    ];
    pub const DEFAULT: Expiry = Expiry::OneDay;

    pub fn parse(s: &str) -> Option<Expiry> {
        Some(match s {
            "10m" => Expiry::TenMinutes,
            "1h" => Expiry::OneHour,
            "1d" => Expiry::OneDay,
            "1w" => Expiry::OneWeek,
            "never" => Expiry::Never,
            _ => return None,
        })
    }

    pub fn code(self) -> &'static str {
        match self {
            Expiry::TenMinutes => "10m",
            Expiry::OneHour => "1h",
            Expiry::OneDay => "1d",
            Expiry::OneWeek => "1w",
            Expiry::Never => "never",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Expiry::TenMinutes => "10 minutes",
            Expiry::OneHour => "1 hour",
            Expiry::OneDay => "1 day",
            Expiry::OneWeek => "1 week",
            Expiry::Never => "Never",
        }
    }

    pub fn duration(self) -> Option<Duration> {
        match self {
            Expiry::TenMinutes => Some(Duration::minutes(10)),
            Expiry::OneHour => Some(Duration::hours(1)),
            Expiry::OneDay => Some(Duration::days(1)),
            Expiry::OneWeek => Some(Duration::weeks(1)),
            Expiry::Never => None,
        }
    }

    /// Absolute expiry time for a paste created at `now`.
    pub fn expires_at(self, now: OffsetDateTime) -> Option<OffsetDateTime> {
        self.duration().map(|d| now + d)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Unlisted,
}

impl Visibility {
    pub fn parse(s: &str) -> Option<Visibility> {
        match s {
            "public" => Some(Visibility::Public),
            "unlisted" => Some(Visibility::Unlisted),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Public => "public",
            Visibility::Unlisted => "unlisted",
        }
    }
}

/// Raw create input, shared by the JSON API and the HTML form.
#[derive(Clone, Debug, Default)]
pub struct CreateInput {
    pub content: String,
    pub title: Option<String>,
    pub language: Option<String>,
    pub expires_in: Option<String>,
    pub burn_after_read: bool,
    pub password: Option<String>,
    pub visibility: Option<String>,
}

/// A validated paste, ready to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPaste {
    pub content: String,
    pub title: String,
    pub language: String,
    pub expiry: Expiry,
    pub burn_after_read: bool,
    pub password: Option<String>,
    pub visibility: Visibility,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub field: &'static str,
    pub message: String,
    /// The content is over [`MAX_CONTENT_BYTES`] (answered with 413 rather than 400).
    pub too_large: bool,
}

impl ValidationError {
    fn new(field: &'static str, message: impl Into<String>) -> Self {
        ValidationError {
            field,
            message: message.into(),
            too_large: false,
        }
    }
}

pub fn validate(input: CreateInput) -> Result<NewPaste, ValidationError> {
    let content = input.content;
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ValidationError {
            field: "content",
            message: format!(
                "Content is {} bytes; the limit is {} bytes (512 KiB)",
                content.len(),
                MAX_CONTENT_BYTES
            ),
            too_large: true,
        });
    }
    if content.trim().is_empty() {
        return Err(ValidationError::new("content", "Content must not be empty"));
    }
    if content.contains('\0') {
        return Err(ValidationError::new(
            "content",
            "Content must not contain NUL characters",
        ));
    }

    let title = input.title.unwrap_or_default().trim().to_string();
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(ValidationError::new(
            "title",
            format!("Title must be at most {MAX_TITLE_CHARS} characters"),
        ));
    }
    if title.chars().any(char::is_control) {
        return Err(ValidationError::new(
            "title",
            "Title must not contain control characters",
        ));
    }

    let language = match input.language.as_deref().map(str::trim) {
        None | Some("") => "text".to_string(),
        Some(l) => {
            let l = l.to_ascii_lowercase();
            if !LANGUAGES.iter().any(|(c, _)| *c == l) {
                return Err(ValidationError::new(
                    "language",
                    format!(
                        "Unknown language {l:?}; use one of: {}",
                        LANGUAGES
                            .iter()
                            .map(|(c, _)| *c)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
            l
        }
    };

    let expiry = match input.expires_in.as_deref().map(str::trim) {
        None | Some("") => Expiry::DEFAULT,
        Some(e) => Expiry::parse(e).ok_or_else(|| {
            ValidationError::new(
                "expires_in",
                "expires_in must be one of 10m, 1h, 1d, 1w, never",
            )
        })?,
    };

    let visibility = match input.visibility.as_deref().map(str::trim) {
        None | Some("") => Visibility::Unlisted,
        Some(v) => Visibility::parse(v).ok_or_else(|| {
            ValidationError::new("visibility", "visibility must be public or unlisted")
        })?,
    };

    // An empty password field means "no password". Passwords are not trimmed.
    let password = input.password.filter(|p| !p.is_empty());
    if let Some(p) = &password {
        if p.chars().count() > MAX_PASSWORD_CHARS {
            return Err(ValidationError::new(
                "password",
                format!("Password must be at most {MAX_PASSWORD_CHARS} characters"),
            ));
        }
        if p.contains('\0') {
            return Err(ValidationError::new(
                "password",
                "Password must not contain NUL characters",
            ));
        }
    }

    Ok(NewPaste {
        content,
        title,
        language,
        expiry,
        burn_after_read: input.burn_after_read,
        password,
        visibility,
    })
}

/// Form submissions arrive with CRLF line endings; store plain LF.
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteState {
    Available,
    Expired,
    Burned,
}

/// Availability of a stored paste at `now`. Burned wins over expired.
pub fn state_at(
    expires_at: Option<OffsetDateTime>,
    burned_at: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> PasteState {
    if burned_at.is_some() {
        PasteState::Burned
    } else if expires_at.is_some_and(|e| e <= now) {
        PasteState::Expired
    } else {
        PasteState::Available
    }
}

/// "in 59 minutes", "in 3 days", "2 hours ago": coarse human time for the UI.
pub fn humanize(target: OffsetDateTime, now: OffsetDateTime) -> String {
    let d = target - now;
    let future = d.is_positive();
    let secs = d.whole_seconds().unsigned_abs();
    let (n, unit) = if secs < 60 {
        return if future {
            "in less than a minute".into()
        } else {
            "just now".into()
        };
    } else if secs < 3600 {
        (secs / 60, "minute")
    } else if secs < 86_400 {
        (secs / 3600, "hour")
    } else {
        (secs / 86_400, "day")
    };
    let plural = if n == 1 { "" } else { "s" };
    if future {
        format!("in {n} {unit}{plural}")
    } else {
        format!("{n} {unit}{plural} ago")
    }
}

/// "1.2 KiB" style sizes.
pub fn format_size(bytes: i64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(content: &str) -> CreateInput {
        CreateInput {
            content: content.into(),
            ..Default::default()
        }
    }

    #[test]
    fn defaults_apply() {
        let p = validate(input("hello")).unwrap();
        assert_eq!(p.language, "text");
        assert_eq!(p.expiry, Expiry::OneDay);
        assert_eq!(p.visibility, Visibility::Unlisted);
        assert_eq!(p.title, "");
        assert_eq!(p.password, None);
        assert!(!p.burn_after_read);
    }

    #[test]
    fn content_rules() {
        assert_eq!(validate(input("   \n\t")).unwrap_err().field, "content");
        assert_eq!(validate(input("a\0b")).unwrap_err().field, "content");
        let exact = "a".repeat(MAX_CONTENT_BYTES);
        assert!(validate(input(&exact)).is_ok());
        let over = validate(input(&format!("{exact}a"))).unwrap_err();
        assert!(over.too_large);
        assert_eq!(over.field, "content");
        // The limit is in bytes, not characters: 'é' is two bytes.
        let multibyte = "é".repeat(MAX_CONTENT_BYTES / 2 + 1);
        assert!(validate(input(&multibyte)).unwrap_err().too_large);
    }

    #[test]
    fn title_rules() {
        let mut i = input("x");
        i.title = Some("  My title  ".into());
        assert_eq!(validate(i.clone()).unwrap().title, "My title");
        i.title = Some("t".repeat(MAX_TITLE_CHARS + 1));
        assert_eq!(validate(i.clone()).unwrap_err().field, "title");
        i.title = Some("bad\u{7}".into());
        assert_eq!(validate(i).unwrap_err().field, "title");
    }

    #[test]
    fn language_rules() {
        let mut i = input("x");
        i.language = Some("Rust".into());
        assert_eq!(validate(i.clone()).unwrap().language, "rust");
        i.language = Some("brainfuck".into());
        assert_eq!(validate(i).unwrap_err().field, "language");
        assert_eq!(language_name("rust"), "Rust");
        assert_eq!(language_name("nope"), "Plain text");
    }

    #[test]
    fn expiry_and_visibility_rules() {
        let mut i = input("x");
        for e in Expiry::ALL {
            i.expires_in = Some(e.code().into());
            assert_eq!(validate(i.clone()).unwrap().expiry, e);
            assert_eq!(Expiry::parse(e.code()), Some(e));
        }
        i.expires_in = Some("2d".into());
        assert_eq!(validate(i.clone()).unwrap_err().field, "expires_in");
        i.expires_in = None;
        i.visibility = Some("public".into());
        assert_eq!(validate(i.clone()).unwrap().visibility, Visibility::Public);
        i.visibility = Some("secret".into());
        assert_eq!(validate(i).unwrap_err().field, "visibility");
    }

    #[test]
    fn password_rules() {
        let mut i = input("x");
        i.password = Some(String::new());
        assert_eq!(validate(i.clone()).unwrap().password, None);
        i.password = Some(" spaced ".into());
        assert_eq!(
            validate(i.clone()).unwrap().password.as_deref(),
            Some(" spaced ")
        );
        i.password = Some("p".repeat(MAX_PASSWORD_CHARS + 1));
        assert_eq!(validate(i).unwrap_err().field, "password");
    }

    #[test]
    fn expiry_durations() {
        let now = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(
            Expiry::TenMinutes.expires_at(now),
            Some(now + Duration::minutes(10))
        );
        assert_eq!(
            Expiry::OneHour.expires_at(now),
            Some(now + Duration::hours(1))
        );
        assert_eq!(
            Expiry::OneDay.expires_at(now),
            Some(now + Duration::days(1))
        );
        assert_eq!(
            Expiry::OneWeek.expires_at(now),
            Some(now + Duration::days(7))
        );
        assert_eq!(Expiry::Never.expires_at(now), None);
    }

    #[test]
    fn state_machine() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(100);
        let past = now - Duration::seconds(1);
        let future = now + Duration::seconds(1);
        assert_eq!(state_at(None, None, now), PasteState::Available);
        assert_eq!(state_at(Some(future), None, now), PasteState::Available);
        assert_eq!(state_at(Some(now), None, now), PasteState::Expired);
        assert_eq!(state_at(Some(past), None, now), PasteState::Expired);
        assert_eq!(state_at(None, Some(past), now), PasteState::Burned);
        assert_eq!(state_at(Some(past), Some(past), now), PasteState::Burned);
    }

    #[test]
    fn humanize_and_size() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(10);
        assert_eq!(
            humanize(now + Duration::seconds(30), now),
            "in less than a minute"
        );
        assert_eq!(humanize(now + Duration::minutes(59), now), "in 59 minutes");
        assert_eq!(humanize(now + Duration::hours(1), now), "in 1 hour");
        assert_eq!(humanize(now - Duration::days(3), now), "3 days ago");
        assert_eq!(humanize(now - Duration::seconds(5), now), "just now");
        assert_eq!(format_size(10), "10 B");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(normalize_newlines("a\r\nb\n"), "a\nb\n");
    }
}
