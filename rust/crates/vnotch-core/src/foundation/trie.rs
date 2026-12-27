//! Dense ASCII keyword trie supporting exact and reversed suffix matching.

/// Dense transition trie over `[a-z0-9_.-]` matching `Native/vnotch_keyword_trie.h`.
#[derive(Debug, Clone)]
pub struct KeywordTrie {
    nodes: Vec<TrieNode>,
    reversed: bool,
}

#[derive(Debug, Clone, Copy)]
struct TrieNode {
    next: [u16; 39],
    terminal: bool,
}

impl Default for TrieNode {
    fn default() -> Self {
        Self {
            next: [0; 39],
            terminal: false,
        }
    }
}

const SYMBOL_TABLE: [u8; 256] = {
    let mut t = [0xFFu8; 256];
    let mut b = 0u8;
    loop {
        let lower = if b >= b'A' && b <= b'Z' { b + 32 } else { b };
        if lower >= b'a' && lower <= b'z' {
            t[b as usize] = lower - b'a';
        } else if lower >= b'0' && lower <= b'9' {
            t[b as usize] = 26 + (lower - b'0');
        } else if lower == b'_' {
            t[b as usize] = 36;
        } else if lower == b'-' {
            t[b as usize] = 37;
        } else if lower == b'.' {
            t[b as usize] = 38;
        }
        if b == 255 {
            break;
        }
        b += 1;
    }
    t
};

impl KeywordTrie {
    /// Builds a keyword trie from ASCII keyword patterns.
    ///
    /// Returns `None` if any word contains a character outside `[a-zA-Z0-9_.-]`
    /// or the node count exceeds `u16::MAX`.
    #[must_use]
    pub fn build(words: &[&str], reversed: bool) -> Option<Self> {
        let mut nodes = vec![TrieNode::default()];
        for &word in words {
            let mut node = 0usize;
            let bytes = word.as_bytes();
            for i in 0..bytes.len() {
                let b = bytes[if reversed { bytes.len() - i - 1 } else { i }];
                let sym = Self::symbol(b)?;
                let next_idx = nodes[node].next[sym];
                if next_idx == 0 {
                    let created = u16::try_from(nodes.len()).ok()?;
                    nodes.push(TrieNode::default());
                    nodes[node].next[sym] = created;
                    node = usize::from(created);
                } else {
                    node = usize::from(next_idx);
                }
            }
            nodes[node].terminal = true;
        }
        Some(Self { nodes, reversed })
    }

    #[inline]
    const fn symbol(b: u8) -> Option<usize> {
        let s = SYMBOL_TABLE[b as usize];
        if s == 0xFF { None } else { Some(s as usize) }
    }

    /// Returns `true` if `text` matches a complete keyword stored in the trie.
    #[must_use]
    pub fn contains(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        let mut node = 0usize;
        for i in 0..bytes.len() {
            let b = bytes[if self.reversed {
                bytes.len() - i - 1
            } else {
                i
            }];
            let Some(sym) = Self::symbol(b) else {
                return false;
            };
            let next = self.nodes[node].next[sym];
            if next == 0 {
                return false;
            }
            node = usize::from(next);
        }
        self.nodes[node].terminal
    }

    /// Returns `true` if any suffix of `text` matches a keyword and satisfies `accept(suffix_len)`.
    pub fn matches_suffix<F>(&self, text: &str, mut accept: F) -> bool
    where
        F: FnMut(usize) -> bool,
    {
        let bytes = text.as_bytes();
        let mut node = 0usize;
        for i in 0..bytes.len() {
            let b = bytes[bytes.len() - i - 1];
            let Some(sym) = Self::symbol(b) else {
                return false;
            };
            let next = self.nodes[node].next[sym];
            if next == 0 {
                return false;
            }
            node = usize::from(next);
            if self.nodes[node].terminal && accept(i + 1) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trie_exact_and_suffix_matching_work() {
        let forward = KeywordTrie::build(&["api_key", "access-token", "foo.bar"], false).unwrap();
        assert!(forward.contains("API_KEY"));
        assert!(forward.contains("foo.bar"));
        assert!(!forward.contains("api"));

        let rev = KeywordTrie::build(&["token", "secret"], true).unwrap();
        assert!(rev.matches_suffix("my_access_token", |len| len == 5));
        assert!(!rev.matches_suffix("my_access_token", |len| len == 6));
    }
}
