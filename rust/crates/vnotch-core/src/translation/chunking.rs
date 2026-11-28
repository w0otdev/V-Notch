//! SentencePiece token chunking for Lite CPU translation (`LiteTranslationChunks.h`).

const WORD_START: &str = "▁";

fn piece_text(piece: &str) -> &str {
    piece.strip_prefix(WORD_START).unwrap_or(piece)
}

fn is_closer(piece: &str) -> bool {
    matches!(
        piece,
        "\"" | "'" | "”" | "’" | ")" | "]" | "}" | "»" | "」" | "』" | "）"
    )
}

fn is_sentence_end(piece: &str) -> bool {
    const ENDS: [&str; 10] = [".", "!", "?", "。", "！", "？", "؟", "۔", "।", "॥"];
    ENDS.iter().any(|s| piece.ends_with(s))
}

fn is_unspaced_sentence_end(piece: &str) -> bool {
    const ENDS: [&str; 7] = ["。", "！", "？", "؟", "۔", "।", "॥"];
    ENDS.iter().any(|s| piece.ends_with(s))
}

fn is_clause_end(piece: &str) -> bool {
    const ENDS: [&str; 7] = [",", ";", ":", "，", "；", "،", "؛"];
    ENDS.iter().any(|s| piece.ends_with(s))
}

fn is_abbreviation(tokens: &[&str], begin: usize, last: usize) -> bool {
    const NAMES: [&str; 20] = [
        "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e", "u.s", "u.k",
        "no", "fig", "approx", "dept", "inc", "ltd",
    ];
    let mut first = last;
    while first > begin && !tokens[first].starts_with(WORD_START) {
        first -= 1;
    }
    let mut buf = [0u8; 32];
    let mut len = 0usize;
    for &tok in &tokens[first..=last] {
        for b in piece_text(tok).bytes() {
            if len == buf.len() {
                return false;
            }
            buf[len] = b.to_ascii_lowercase();
            len += 1;
        }
    }
    if len > 0 && buf[len - 1] == b'.' {
        len -= 1;
    }
    let val = &buf[..len];
    if len == 1 && val[0].is_ascii_lowercase() {
        return true;
    }
    NAMES.iter().any(|n| n.as_bytes() == val)
}

fn scan_chunk_boundaries(
    tokens: &[&str],
    begin: usize,
    hard: usize,
    budget: usize,
) -> (usize, usize) {
    let mut sentence = begin;
    let mut clause = begin;
    for end in (begin + 1)..=hard {
        let piece = tokens[end - 1];
        let mut after = end;
        while after < tokens.len() && is_closer(tokens[after]) {
            after += 1;
        }
        if after > hard {
            continue;
        }
        let spaced = after == tokens.len() || tokens[after].starts_with(WORD_START);
        if is_sentence_end(piece)
            && (spaced || is_unspaced_sentence_end(piece))
            && (!piece.ends_with('.') || !is_abbreviation(tokens, begin, end - 1))
        {
            sentence = after;
        } else if end >= begin + budget / 2
            && (spaced || piece.ends_with('，') || piece.ends_with('；'))
            && is_clause_end(piece)
        {
            clause = after;
        }
    }
    (sentence, clause)
}

/// Finds the optimal chunk end index in `[begin, begin + budget]` preferring sentence, clause, then word boundaries.
#[must_use]
pub fn find_chunk_end(tokens: &[&str], begin: usize, budget: usize) -> usize {
    if begin >= tokens.len() || budget == 0 {
        return begin;
    }
    let hard = begin + budget.min(tokens.len() - begin);
    if hard == tokens.len() {
        return hard;
    }
    let (sentence, clause) = scan_chunk_boundaries(tokens, begin, hard, budget);
    if sentence > begin {
        return sentence;
    }
    if clause > begin {
        return clause;
    }
    let mut word = hard;
    while word > begin + budget / 2 && !tokens[word].starts_with(WORD_START) {
        word -= 1;
    }
    if word > begin + budget / 2 {
        word
    } else {
        hard
    }
}
