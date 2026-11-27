//! Configuration, read only from environment variables. Invalid values fail fast at startup.

use std::fmt;

/// Default accent colour when `BRAND_PRIMARY` is unset.
pub const DEFAULT_BRAND_PRIMARY: &str = "#06b6d4";

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub port: u16,
    /// Public origin without a trailing slash, e.g. `https://paste.example.com`.
    pub base_url: Option<String>,
    pub seed_demo_data: bool,
    pub rate_limit_per_minute: u32,
    /// Lower-cased header name carrying the client IP behind a trusted proxy.
    pub proxy_header: Option<String>,
    pub sweep_interval_secs: u64,
    pub database_pool_size: u32,
    pub log_level: String,
    pub brand: Brand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brand {
    pub name: String,
    pub logo_url: Option<String>,
    /// `#rrggbb`, lower case.
    pub primary: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Builds the configuration from any key lookup (the process environment in production).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let val = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let database_url = val("DATABASE_URL").ok_or_else(|| {
            ConfigError(
                "DATABASE_URL is required (e.g. postgres://user:pass@host:5432/db)".to_string(),
            )
        })?;
        if !(database_url.starts_with("postgres://") || database_url.starts_with("postgresql://")) {
            return Err(ConfigError(
                "DATABASE_URL must start with postgres:// or postgresql://".to_string(),
            ));
        }

        let port = parse_num::<u16>("PORT", val("PORT"), 8080, 1, u16::MAX)?;

        let base_url = match val("BASE_URL") {
            None => None,
            Some(u) => {
                let u = u.trim_end_matches('/').to_string();
                if !(u.starts_with("http://") || u.starts_with("https://"))
                    || u.contains(char::is_whitespace)
                {
                    return Err(ConfigError(
                        "BASE_URL must be an http(s) origin such as https://paste.example.com"
                            .to_string(),
                    ));
                }
                Some(u)
            }
        };

        let seed_demo_data = parse_bool("SEED_DEMO_DATA", val("SEED_DEMO_DATA"), true)?;
        let rate_limit_per_minute = parse_num(
            "RATE_LIMIT_PER_MINUTE",
            val("RATE_LIMIT_PER_MINUTE"),
            20,
            1,
            100_000,
        )?;
        let proxy_header = match val("PROXY_HEADER") {
            None => None,
            Some(h) => {
                if !h
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err(ConfigError(
                        "PROXY_HEADER must be a header name such as CF-Connecting-IP".to_string(),
                    ));
                }
                Some(h.to_ascii_lowercase())
            }
        };
        let sweep_interval_secs = parse_num(
            "SWEEP_INTERVAL_SECS",
            val("SWEEP_INTERVAL_SECS"),
            60,
            1,
            86_400,
        )?;
        let database_pool_size =
            parse_num("DATABASE_POOL_SIZE", val("DATABASE_POOL_SIZE"), 5, 1, 100)?;
        let log_level = val("LOG_LEVEL").unwrap_or_else(|| "info".to_string());

        let name = val("BRAND_NAME").unwrap_or_else(|| "Syncbay".to_string());
        if name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Err(ConfigError(
                "BRAND_NAME must be at most 60 characters without control characters".to_string(),
            ));
        }
        let logo_url = match val("BRAND_LOGO_URL") {
            None => None,
            Some(u) => {
                let ok =
                    (u.starts_with("https://") || u.starts_with("http://") || u.starts_with('/'))
                        && !u.contains(char::is_whitespace)
                        && !u.contains(['"', '<', '>']);
                if !ok {
                    return Err(ConfigError(
                        "BRAND_LOGO_URL must be an http(s) URL or an absolute path".to_string(),
                    ));
                }
                Some(u)
            }
        };
        let primary = match val("BRAND_PRIMARY") {
            None => DEFAULT_BRAND_PRIMARY.to_string(),
            Some(c) => parse_hex_color(&c).ok_or_else(|| {
                ConfigError("BRAND_PRIMARY must be a hex colour such as #06b6d4".to_string())
            })?,
        };

        Ok(Config {
            database_url,
            port,
            base_url,
            seed_demo_data,
            rate_limit_per_minute,
            proxy_header,
            sweep_interval_secs,
            database_pool_size,
            log_level,
            brand: Brand {
                name,
                logo_url,
                primary,
            },
        })
    }
}

fn parse_num<T>(key: &str, v: Option<String>, default: T, min: T, max: T) -> Result<T, ConfigError>
where
    T: std::str::FromStr + PartialOrd + Copy + fmt::Display,
{
    match v {
        None => Ok(default),
        Some(s) => match s.parse::<T>() {
            Ok(n) if n >= min && n <= max => Ok(n),
            _ => Err(ConfigError(format!(
                "{key} must be a number between {min} and {max}, got {s:?}"
            ))),
        },
    }
}

fn parse_bool(key: &str, v: Option<String>, default: bool) -> Result<bool, ConfigError> {
    match v.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => Ok(default),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some("0" | "false" | "no" | "off") => Ok(false),
        Some(other) => Err(ConfigError(format!(
            "{key} must be true or false, got {other:?}"
        ))),
    }
}

/// Normalises `#abc` / `#aabbcc` (case-insensitive) to `#aabbcc`.
pub fn parse_hex_color(s: &str) -> Option<String> {
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let full = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => hex.to_string(),
        _ => return None,
    };
    Some(format!("#{}", full.to_ascii_lowercase()))
}

impl Brand {
    /// Text colour (`#ffffff` or a near-black) with the better WCAG contrast on `primary`.
    pub fn contrast_text(&self) -> &'static str {
        let lum = relative_luminance(&self.primary);
        let dark = 0.0079; // luminance of #0b1220
        let white_ratio = 1.05 / (lum + 0.05);
        let dark_ratio = (lum + 0.05) / (dark + 0.05);
        if white_ratio >= dark_ratio {
            "#ffffff"
        } else {
            "#0b1220"
        }
    }

    /// The `/brand.css` stylesheet: branding as CSS custom properties.
    pub fn css(&self) -> String {
        let mut name = String::with_capacity(self.name.len() + 2);
        for c in self.name.chars() {
            match c {
                '"' | '\\' | '<' | '>' => name.push_str(&format!("\\{:x} ", c as u32)),
                c => name.push(c),
            }
        }
        format!(
            ":root{{--brand-primary:{};--brand-contrast:{};--brand-name:\"{}\";}}\n",
            self.primary,
            self.contrast_text(),
            name
        )
    }
}

fn relative_luminance(hex: &str) -> f64 {
    let h = hex.trim_start_matches('#');
    let ch = |i: usize| {
        let v = u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(0) + 0.7152 * ch(2) + 0.0722 * ch(4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    const DB: (&str, &str) = ("DATABASE_URL", "postgres://u:p@localhost:5432/db");

    #[test]
    fn database_url_is_required() {
        let err = cfg(&[]).unwrap_err();
        assert!(err.0.contains("DATABASE_URL is required"));
        assert!(cfg(&[("DATABASE_URL", "mysql://x")]).is_err());
    }

    #[test]
    fn defaults() {
        let c = cfg(&[DB]).unwrap();
        assert_eq!(c.port, 8080);
        assert!(c.seed_demo_data);
        assert_eq!(c.rate_limit_per_minute, 20);
        assert_eq!(c.database_pool_size, 5);
        assert_eq!(c.base_url, None);
        assert_eq!(c.brand.name, "Syncbay");
        assert_eq!(c.brand.primary, "#06b6d4");
    }

    #[test]
    fn rejects_bad_values() {
        assert!(cfg(&[DB, ("PORT", "0")]).is_err());
        assert!(cfg(&[DB, ("PORT", "abc")]).is_err());
        assert!(cfg(&[DB, ("SEED_DEMO_DATA", "maybe")]).is_err());
        assert!(cfg(&[DB, ("BASE_URL", "paste.example.com")]).is_err());
        assert!(cfg(&[DB, ("BRAND_PRIMARY", "cyan")]).is_err());
        assert!(cfg(&[DB, ("BRAND_LOGO_URL", "javascript:alert(1)")]).is_err());
        assert!(cfg(&[DB, ("PROXY_HEADER", "X-Real-IP: 1")]).is_err());
    }

    #[test]
    fn normalises_values() {
        let c = cfg(&[
            DB,
            ("BASE_URL", "https://paste.example.com/"),
            ("BRAND_PRIMARY", "#ABC"),
            ("PROXY_HEADER", "CF-Connecting-IP"),
            ("SEED_DEMO_DATA", "false"),
        ])
        .unwrap();
        assert_eq!(c.base_url.as_deref(), Some("https://paste.example.com"));
        assert_eq!(c.brand.primary, "#aabbcc");
        assert_eq!(c.proxy_header.as_deref(), Some("cf-connecting-ip"));
        assert!(!c.seed_demo_data);
    }

    #[test]
    fn brand_css_escapes_name_and_picks_contrast() {
        let b = Brand {
            name: "A\"</style>".into(),
            logo_url: None,
            primary: "#06b6d4".into(),
        };
        let css = b.css();
        assert!(!css.contains("</style>"));
        assert!(css.contains("--brand-primary:#06b6d4"));
        assert_eq!(b.contrast_text(), "#0b1220");
        let dark = Brand {
            primary: "#1e3a8a".into(),
            ..b
        };
        assert_eq!(dark.contrast_text(), "#ffffff");
    }
}
