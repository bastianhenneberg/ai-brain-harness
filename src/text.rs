//! Small text helpers more than one module needs.

/// `text` cut to at most `limit` characters, the last one then being `…`.
///
/// Cuts on characters, not bytes: a cut inside a multi-byte character would
/// panic, and umlauts are the rule in names here.
pub fn shorten(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();

    if chars.len() <= limit {
        return text.to_string();
    }

    format!(
        "{}…",
        chars[..limit.saturating_sub(1)].iter().collect::<String>()
    )
}
