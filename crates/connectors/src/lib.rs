//! Job sources. Each module implements [`jobhunt_core::Connector`] for one
//! platform using its official/public API only.
//!
//! | id          | kind      | key needed | notes                                        |
//! |-------------|-----------|------------|----------------------------------------------|
//! | `hn`        | social    | no         | Monthly "Ask HN: Who is hiring?" thread      |
//! | `greenhouse`| job board | no         | Per-company boards you list in config        |
//! | `lever`     | job board | no         | Per-company boards you list in config        |
//! | `ashby`     | job board | no         | Per-company boards you list in config        |
//! | `remoteok`  | job board | no         | Must link back to Remote OK (attribution)    |
//! | `arbeitnow` | job board | no         | Mostly EU; non-commercial                    |
//! | `adzuna`    | job board | free key   | Attribution required; per-country            |
//! | `mastodon`  | social    | no         | Hashtag timelines across instances           |
//! | `bluesky`   | social    | no*        | *undocumented unauthenticated search host    |
//! | `reddit`    | social    | yes        | OAuth app; approval required by Reddit       |

pub mod adzuna;
pub mod arbeitnow;
pub mod ashby;
pub mod bluesky;
pub mod greenhouse;
pub mod hn;
pub mod lever;
pub mod mastodon;
pub mod reddit;
pub mod remoteok;

use chrono::{DateTime, TimeZone, Utc};
use jobhunt_core::{ConnectorError, text};

/// Convert HTML (possibly entity-escaped, as Greenhouse returns it) to plain text.
pub fn html_to_text(html: &str) -> String {
    let html = if html.contains("&lt;") {
        text::decode_entities(html)
    } else {
        html.to_string()
    };
    match html2text::from_read(html.as_bytes(), 10_000) {
        Ok(s) => tidy(&s),
        Err(_) => tidy(&text::decode_entities(&strip_tags(&html))),
    }
}

/// Collapse 3+ blank lines and trailing spaces left by HTML conversion.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

pub(crate) fn from_epoch_secs(s: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_opt(s, 0).single()
}

pub(crate) fn from_epoch_millis(ms: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_millis_opt(ms).single()
}

pub(crate) fn parse_rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// GET a URL and decode JSON, mapping common HTTP failures to connector errors.
pub(crate) async fn get_json<T: serde::de::DeserializeOwned>(
    source: &'static str,
    req: reqwest::RequestBuilder,
) -> Result<T, ConnectorError> {
    let resp = req.send().await?;
    match resp.status().as_u16() {
        200..=299 => {}
        429 => return Err(ConnectorError::RateLimited(source)),
        401 | 403 => {
            return Err(ConnectorError::Unexpected(format!(
                "{source}: access denied (HTTP {}) — check credentials or whether the API still allows this request",
                resp.status().as_u16()
            )));
        }
        404 => {
            return Err(ConnectorError::Unexpected(format!(
                "{source}: not found (check the board/company slug)"
            )));
        }
        s => return Err(ConnectorError::Unexpected(format!("{source}: HTTP {s}"))),
    }
    let bytes = resp.bytes().await?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ConnectorError::Unexpected(format!("{source}: could not parse response: {e}")))
}

/// Read a required secret from the environment.
pub(crate) fn env_secret(source_id: &'static str, var: &str) -> Result<String, ConnectorError> {
    std::env::var(var)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| ConnectorError::MissingCredentials {
            source_id,
            hint: format!("set ${var}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_conversion_handles_escaped_html() {
        let t = html_to_text("&lt;p&gt;Hello &amp;amp; &lt;b&gt;welcome&lt;/b&gt;&lt;/p&gt;");
        assert!(t.contains("Hello"), "{t}");
        assert!(t.contains("welcome"), "{t}");
        assert!(!t.contains("<p>"), "{t}");
    }
}
