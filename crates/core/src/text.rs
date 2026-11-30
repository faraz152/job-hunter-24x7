//! Small, dependency-free text helpers shared by connectors and extractors.

use crate::RemoteKind;

/// Collapse runs of whitespace to single spaces and trim.
pub fn squash_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lowercase, keep alphanumerics, collapse everything else to single spaces.
/// Also drops common company suffixes so "Acme, Inc." == "acme".
pub fn normalize_key(s: &str) -> String {
    const SUFFIXES: &[&str] = &[
        "inc", "llc", "ltd", "gmbh", "corp", "co", "sa", "bv", "ag", "plc",
    ];
    let lowered: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect();
    lowered
        .split_whitespace()
        .filter(|w| !SUFFIXES.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Best-effort remote/hybrid/onsite guess from location + title text.
pub fn guess_remote(location: &str, title: &str) -> RemoteKind {
    let hay = format!("{location} {title}").to_lowercase();
    if hay.contains("hybrid") {
        RemoteKind::Hybrid
    } else if hay.contains("remote") || hay.contains("anywhere") || hay.contains("distributed") {
        RemoteKind::Remote
    } else if hay.contains("onsite") || hay.contains("on-site") || hay.contains("in office") {
        RemoteKind::Onsite
    } else {
        RemoteKind::Unknown
    }
}

/// Decode the handful of HTML entities that survive in API text fields.
pub fn decode_entities(s: &str) -> String {
    s.replace("&#x2F;", "/")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// Truncate to at most `max` characters on a char boundary, adding an ellipsis.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_drops_suffixes() {
        assert_eq!(normalize_key("Acme, Inc."), "acme");
        assert_eq!(normalize_key("  Foo-Bar   GmbH "), "foo bar");
    }

    #[test]
    fn truncate_respects_chars() {
        assert_eq!(truncate("héllo wörld", 5), "héll…");
        assert_eq!(truncate("hi", 5), "hi");
    }
}
