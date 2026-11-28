//! maud templates. All dynamic text is escaped by maud; there is no inline script or style.

use maud::{DOCTYPE, Markup, html};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::config::Brand;
use crate::paste::{self, Expiry, LANGUAGES};
use crate::store::{Created, PasteRow, PasteSummary};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Values echoed back into the create form after a validation error (never the password).
#[derive(Clone, Debug)]
pub struct FormValues {
    pub content: String,
    pub title: String,
    pub language: String,
    pub expires_in: String,
    pub visibility: String,
    pub burn_after_read: bool,
}

impl Default for FormValues {
    fn default() -> Self {
        FormValues {
            content: String::new(),
            title: String::new(),
            language: "text".into(),
            expires_in: Expiry::DEFAULT.code().into(),
            visibility: "unlisted".into(),
            burn_after_read: false,
        }
    }
}

fn iso(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

fn layout(brand: &Brand, title: &str, main: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="light dark";
                meta name="robots" content="noindex";
                title { (title) " · " (brand.name) }
                link rel="stylesheet" href="/brand.css";
                link rel="stylesheet" href={ "/static/app.css?v=" (VERSION) };
                script src={ "/static/theme.js?v=" (VERSION) } {}
                script src={ "/static/app.js?v=" (VERSION) } defer {}
            }
            body {
                a.skip href="#main" { "Skip to content" }
                header.bar {
                    a.brand href="/" {
                        @if let Some(logo) = &brand.logo_url {
                            img src=(logo) alt="" width="28" height="28";
                        } @else {
                            span.logo aria-hidden="true" { "{ }" }
                        }
                        span { (brand.name) }
                    }
                    nav aria-label="Main" {
                        a href="/" { "New paste" }
                        a href="/#api" { "API" }
                        button.theme-toggle type="button" id="theme-toggle" aria-label="Toggle dark mode" aria-pressed="false" {
                            span.icon-sun aria-hidden="true" { "☀" }
                            span.icon-moon aria-hidden="true" { "☾" }
                        }
                    }
                }
                main id="main" { (main) }
                footer.foot {
                    p {
                        "Pastebin API in Rust · Axum · PostgreSQL · "
                        a href="https://syncbay.app" { "Deploy on Syncbay" }
                    }
                }
            }
        }
    }
}

fn field_error(error: &Option<(&str, String)>, field: &str) -> Option<String> {
    error
        .as_ref()
        .filter(|(f, _)| *f == field)
        .map(|(_, m)| m.clone())
}

pub fn home(
    brand: &Brand,
    v: &FormValues,
    error: Option<(&str, String)>,
    recent: &[PasteSummary],
    now: OffsetDateTime,
    base: &str,
) -> Markup {
    let content_err = field_error(&error, "content");
    let title_err = field_error(&error, "title");
    let password_err = field_error(&error, "password");
    let main = html! {
        div.grid {
            section.card aria-labelledby="new-heading" {
                h1 id="new-heading" { "New paste" }
                @if let Some((_, msg)) = &error {
                    div.alert.error role="alert" id="form-error" { (msg) }
                }
                form method="post" action="/" id="create-form" novalidate {
                    div.field {
                        label for="title" { "Title " span.muted { "(optional)" } }
                        input id="title" name="title" type="text" maxlength="120" value=(v.title)
                            aria-invalid=[title_err.as_ref().map(|_| "true")];
                    }
                    div.row {
                        div.field {
                            label for="language" { "Language" }
                            select id="language" name="language" {
                                @for (code, name) in LANGUAGES {
                                    option value=(code) selected[*code == v.language] { (name) }
                                }
                            }
                        }
                        div.field {
                            label for="expires_in" { "Expires after" }
                            select id="expires_in" name="expires_in" {
                                @for e in Expiry::ALL {
                                    option value=(e.code()) selected[e.code() == v.expires_in] { (e.label()) }
                                }
                            }
                        }
                        div.field {
                            label for="visibility" { "Visibility" }
                            select id="visibility" name="visibility" {
                                option value="unlisted" selected[v.visibility != "public"] { "Unlisted (link only)" }
                                option value="public" selected[v.visibility == "public"] { "Public (listed)" }
                            }
                        }
                    }
                    div.row {
                        div.field {
                            label for="password" { "Password " span.muted { "(optional)" } }
                            input id="password" name="password" type="password" maxlength="128" autocomplete="new-password"
                                aria-invalid=[password_err.as_ref().map(|_| "true")];
                        }
                        div.field.check {
                            input id="burn_after_read" name="burn_after_read" type="checkbox" value="on" checked[v.burn_after_read];
                            label for="burn_after_read" { "Burn after reading" span.hint { "Deleted after the first view" } }
                        }
                    }
                    div.field {
                        label for="content" { "Content" }
                        textarea id="content" name="content" rows="16" spellcheck="false" required
                            aria-describedby="content-help"
                            aria-invalid=[content_err.as_ref().map(|_| "true")] { (v.content) }
                        p.hint id="content-help" {
                            "Up to 512 KiB. "
                            span id="byte-count" aria-live="polite" data-max=(paste::MAX_CONTENT_BYTES) {}
                        }
                    }
                    button.primary type="submit" { "Create paste" }
                }
            }
            aside {
                section.card aria-labelledby="recent-heading" {
                    h2 id="recent-heading" { "Recent public pastes" }
                    @if recent.is_empty() {
                        p.muted { "No public pastes yet." }
                    } @else {
                        ul.recent {
                            @for p in recent {
                                li {
                                    a href={ "/p/" (p.id) } {
                                        @if p.title.is_empty() { "Untitled " (p.id) } @else { (p.title) }
                                    }
                                    span.meta {
                                        span.badge { (paste::language_name(&p.language)) }
                                        " " (paste::format_size(p.size_bytes as i64))
                                        " · " time datetime=(iso(p.created_at)) { (paste::humanize(p.created_at, now)) }
                                    }
                                }
                            }
                        }
                    }
                }
                section.card id="api" aria-labelledby="api-heading" {
                    h2 id="api-heading" { "JSON API" }
                    pre.snippet { code {
                        "curl -X POST " (base) "/api/pastes \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"content\":\"hi\",\"expires_in\":\"1h\"}'"
                    } }
                    dl.api {
                        dt { code { "POST /api/pastes" } } dd { "Create: content, title, language, expires_in (10m · 1h · 1d · 1w · never), burn_after_read, password, visibility" }
                        dt { code { "GET /api/pastes/:id" } } dd { "Read as JSON; " code { "X-Paste-Password" } " for protected pastes" }
                        dt { code { "GET /raw/:id" } } dd { "Plain text" }
                        dt { code { "DELETE /api/pastes/:id" } } dd { code { "Authorization: Bearer <delete token>" } }
                    }
                }
            }
        }
    };
    layout(brand, "New paste", main)
}

pub fn created(brand: &Brand, base: &str, p: &paste::NewPaste, c: &Created) -> Markup {
    let url = format!("{base}/p/{}", c.id);
    let raw = format!("{base}/raw/{}", c.id);
    let main = html! {
        section.card.narrow aria-labelledby="created-heading" {
            h1 id="created-heading" { "Paste created" }
            p.alert.success role="status" {
                "Save the delete token now: it is shown only once."
                @if p.burn_after_read { " This paste is destroyed after its first view, so do not open the link yourself unless you mean to." }
            }
            div.field {
                label for="paste-url" { "Link" }
                div.copyrow {
                    input id="paste-url" data-testid="paste-url" type="text" readonly value=(url);
                    button.secondary type="button" data-copy="paste-url" { "Copy" }
                }
            }
            div.field {
                label for="delete-token" { "Delete token" }
                div.copyrow {
                    input id="delete-token" data-testid="delete-token" type="text" readonly value=(c.delete_token);
                    button.secondary type="button" data-copy="delete-token" { "Copy" }
                }
            }
            ul.facts {
                li { "Language: " (paste::language_name(&p.language)) }
                li { "Size: " (paste::format_size(p.content.len() as i64)) }
                li { "Expires: " @match c.expires_at { Some(e) => { time datetime=(iso(e)) { (paste::humanize(e, c.created_at)) } }, None => "never" } }
                li { "Visibility: " (p.visibility.as_str()) }
                @if p.password.is_some() { li { "Password protected" } }
                @if p.burn_after_read { li { "Burn after reading" } }
            }
            div.actions {
                @if !p.burn_after_read {
                    a.button.primary href={ "/p/" (c.id) } { "Open paste" }
                    a.button.secondary href=(raw) { "Raw" }
                }
                a.button.secondary href="/" { "New paste" }
            }
        }
    };
    layout(brand, "Paste created", main)
}

fn paste_header(row: &PasteRow) -> Markup {
    html! {
        h1 {
            @if row.title.is_empty() { "Untitled paste" } @else { (row.title) }
        }
    }
}

pub fn paste(
    brand: &Brand,
    row: &PasteRow,
    content: &str,
    burned_now: bool,
    now: OffsetDateTime,
) -> Markup {
    let main = html! {
        article.card.wide aria-labelledby="paste-title" {
            div.paste-head id="paste-title" {
                (paste_header(row))
                div.meta {
                    span.badge data-testid="language" { (paste::language_name(&row.language)) }
                    span { (paste::format_size(row.size_bytes as i64)) }
                    span { time datetime=(iso(row.created_at)) { "created " (paste::humanize(row.created_at, now)) } }
                    span {
                        @match row.expires_at {
                            Some(e) => { time datetime=(iso(e)) { "expires " (paste::humanize(e, now)) } },
                            None => "never expires",
                        }
                    }
                    span { (row.views + 1) @if row.views == 0 { " view" } @else { " views" } }
                    @if row.password_hash.is_some() { span.badge { "password" } }
                }
            }
            @if burned_now {
                p.alert.warn role="alert" data-testid="burned-notice" {
                    "This paste has been burned: this was its only view. Copy it now if you need it."
                }
            }
            div.toolbar {
                button.secondary type="button" data-copy-code="code" { "Copy" }
                @if !burned_now && row.password_hash.is_none() {
                    a.button.secondary href={ "/raw/" (row.id) } { "Raw" }
                }
                a.button.secondary href="/" { "New paste" }
            }
            pre.code id="code" tabindex="0" aria-label="Paste content" data-testid="code" {
                code {
                    @for line in content.split('\n') {
                        span.line { (line) }
                    }
                }
            }
            @if !burned_now {
                details.danger-zone {
                    summary { "Delete this paste" }
                    form method="post" action={ "/p/" (row.id) "/delete" } {
                        div.field {
                            label for="token" { "Delete token" }
                            input id="token" name="token" type="text" required autocomplete="off" spellcheck="false";
                        }
                        button.danger type="submit" { "Delete permanently" }
                    }
                }
            }
        }
    };
    let title = if row.title.is_empty() {
        "Paste"
    } else {
        row.title.as_str()
    };
    layout(brand, title, main)
}

pub fn password_form(brand: &Brand, row: &PasteRow, error: Option<&str>) -> Markup {
    let main = html! {
        section.card.narrow aria-labelledby="pw-heading" {
            h1 id="pw-heading" { "Password required" }
            p { "This paste is password protected." @if row.burn_after_read { " It is destroyed after it is shown." } }
            @if let Some(msg) = error {
                div.alert.error role="alert" { (msg) }
            }
            form method="post" action={ "/p/" (row.id) } {
                div.field {
                    label for="password" { "Password" }
                    input id="password" name="password" type="password" required autocomplete="current-password" autofocus
                        aria-invalid=[error.map(|_| "true")];
                }
                button.primary type="submit" { "Unlock" }
            }
        }
    };
    layout(brand, "Password required", main)
}

pub fn burn_confirm(brand: &Brand, row: &PasteRow) -> Markup {
    let main = html! {
        section.card.narrow aria-labelledby="burn-heading" {
            h1 id="burn-heading" { "Burn after reading" }
            p { "This paste will be destroyed as soon as you view it. Nobody, including you, can open it again." }
            form method="post" action={ "/p/" (row.id) } {
                button.primary type="submit" { "Show and destroy" }
            }
        }
    };
    layout(brand, "Burn after reading", main)
}

pub fn deleted(brand: &Brand, id: &str) -> Markup {
    let main = html! {
        section.card.narrow aria-labelledby="del-heading" {
            h1 id="del-heading" { "Paste deleted" }
            p { "Paste " code { (id) } " was permanently deleted." }
            a.button.primary href="/" { "New paste" }
        }
    };
    layout(brand, "Paste deleted", main)
}

pub fn error(brand: &Brand, status: u16, title: &str, message: &str) -> Markup {
    let main = html! {
        section.card.narrow aria-labelledby="err-heading" {
            p.status-code { (status) }
            h1 id="err-heading" { (title) }
            p { (message) }
            a.button.primary href="/" { "New paste" }
        }
    };
    layout(brand, title, main)
}
