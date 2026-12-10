//! Track matching for coalesced metadata and artwork updates, borrowing WPF UTF-16 buffers.
use crate::translation::unicode::to_lower_invariant_char;

/// Track, artist, source and session instance, in ABI field order.
pub type Identity<'a> = [&'a [u16]; 4];

fn folded(value: &[u16]) -> impl Iterator<Item = u32> + '_ {
    char::decode_utf16(value.iter().copied()).map(|c| {
        c.map_or_else(
            |e| 0x11_0000 + u32::from(e.unpaired_surrogate()),
            |c| u32::from(to_lower_invariant_char(c)),
        )
    })
}
fn equal(left: &[u16], right: &[u16]) -> bool {
    left == right || folded(left).eq(folded(right))
}
fn text_equal(value: &[u16], text: &str) -> bool {
    folded(value).eq(text.chars().map(|c| u32::from(to_lower_invariant_char(c))))
}
fn generic_artist(value: &[u16]) -> bool {
    value.is_empty()
        || ["Browser", "YouTube", "SoundCloud", "Unknown Artist"]
            .iter()
            .any(|text| text_equal(value, text))
}
fn artist_prefix(full: &[u16], prefix: &[u16]) -> bool {
    !prefix.is_empty()
        && full.len() > prefix.len() + 2
        && full[prefix.len()..].starts_with(&[44, 32])
        && equal(&full[..prefix.len()], prefix)
}
/// Accepts incomplete generic metadata but rejects explicit conflicting sessions or titles.
#[must_use]
pub fn same_track(left: Identity<'_>, right: Identity<'_>) -> bool {
    if !equal(left[0], right[0])
        || (!left[3].is_empty() && !right[3].is_empty() && left[3] != right[3])
    {
        return false;
    }
    let artist = equal(left[1], right[1])
        || artist_prefix(left[1], right[1])
        || artist_prefix(right[1], left[1])
        || generic_artist(left[1])
        || generic_artist(right[1]);
    let source = equal(left[2], right[2])
        || left[2].is_empty()
        || right[2].is_empty()
        || text_equal(left[2], "Browser")
        || text_equal(right[2], "Browser");
    artist && source
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_partial_artists_and_rejects_conflicting_sessions() {
        let left = ["Tiếng Việt", "Artist, Guest", "Browser", "session-a"]
            .map(|s| s.encode_utf16().collect::<Vec<_>>());
        let mut right =
            ["TIẾNG VIỆT", "Artist", "YouTube", ""].map(|s| s.encode_utf16().collect::<Vec<_>>());
        assert!(same_track(
            left.each_ref().map(Vec::as_slice),
            right.each_ref().map(Vec::as_slice)
        ));
        right[3] = "session-b".encode_utf16().collect();
        assert!(!same_track(
            left.each_ref().map(Vec::as_slice),
            right.each_ref().map(Vec::as_slice)
        ));
    }
}
