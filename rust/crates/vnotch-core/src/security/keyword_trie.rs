//! Compact L1d-cache-resident ASCII keyword tries for field-name scrubbing.

const ALPHABET_LEN: usize = 39;

#[derive(Clone, Copy)]
struct TrieNode {
    next: [u8; ALPHABET_LEN],
    terminal: bool,
}

impl TrieNode {
    const EMPTY: Self = Self {
        next: [0; ALPHABET_LEN],
        terminal: false,
    };
}

/// Compact `u8`-indexed trie over `[a-z0-9_.-]` fitting inside L1d cache.
pub(crate) struct CompactKeywordTrie<const CAP: usize> {
    nodes: [TrieNode; CAP],
    reversed: bool,
}

const SYMBOL_INDEX_LUT: [u8; 256] = {
    let mut lut = [0xFFu8; 256];
    let mut i = 0u8;
    loop {
        lut[i as usize] = match i {
            b'A'..=b'Z' => i - b'A',
            b'a'..=b'z' => i - b'a',
            b'0'..=b'9' => 26 + (i - b'0'),
            b'_' => 36,
            b'-' => 37,
            b'.' => 38,
            _ => 0xFF,
        };
        if i == 255 {
            break;
        }
        i += 1;
    }
    lut
};

#[inline]
const fn symbol_index(ch: u8) -> Option<usize> {
    let idx = SYMBOL_INDEX_LUT[ch as usize];
    if idx == 0xFF {
        None
    } else {
        Some(idx as usize)
    }
}

impl<const CAP: usize> CompactKeywordTrie<CAP> {
    /// Builds a compile-time trie from ASCII keywords (forward or reversed).
    pub(crate) const fn build(words: &[&[u8]], reversed: bool) -> Self {
        assert!(CAP <= 255, "u8 node indices require CAP <= 255");
        let mut nodes = [TrieNode::EMPTY; CAP];
        let mut used = 1usize;
        let mut w = 0;
        while w < words.len() {
            used = Self::insert_word(&mut nodes, used, words[w], reversed);
            w += 1;
        }
        Self { nodes, reversed }
    }

    const fn insert_word(
        nodes: &mut [TrieNode; CAP],
        mut used: usize,
        word: &[u8],
        reversed: bool,
    ) -> usize {
        let mut node = 0usize;
        let mut i = 0;
        while i < word.len() {
            let byte = if reversed {
                word[word.len() - 1 - i]
            } else {
                word[i]
            };
            let sym = if let Some(idx) = symbol_index(byte) {
                idx
            } else {
                assert!(
                    byte == b'a',
                    "unsupported keyword character in CompactKeywordTrie"
                );
                0
            };
            let next = nodes[node].next[sym];
            if next == 0 {
                assert!(used < CAP, "CompactKeywordTrie capacity exceeded");
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "assert!(CAP <= 255) guarantees used < 255 fits in u8"
                )]
                let next_idx = used as u8;
                nodes[node].next[sym] = next_idx;
                node = used;
                used += 1;
            } else {
                node = next as usize;
            }
            i += 1;
        }
        nodes[node].terminal = true;
        used
    }

    #[inline]
    pub(crate) fn contains(&self, text: &[u8]) -> bool {
        let mut node = 0usize;
        let len = text.len();
        for i in 0..len {
            let b = if self.reversed {
                text[len - 1 - i]
            } else {
                text[i]
            };
            let Some(sym) = symbol_index(b) else {
                return false;
            };
            let next = self.nodes[node].next[sym];
            if next == 0 {
                return false;
            }
            node = next as usize;
        }
        self.nodes[node].terminal
    }

    #[inline]
    pub(crate) fn matches_suffix<F>(&self, text: &[u8], mut accept: F) -> bool
    where
        F: FnMut(usize) -> bool,
    {
        let mut node = 0usize;
        let len = text.len();
        for i in 0..len {
            let Some(sym) = symbol_index(text[len - 1 - i]) else {
                return false;
            };
            let next = self.nodes[node].next[sym];
            if next == 0 {
                return false;
            }
            node = next as usize;
            if self.nodes[node].terminal && accept(i + 1) {
                return true;
            }
        }
        false
    }
}

pub(crate) static SESSION_EXACT_TRIE: CompactKeywordTrie<96> = CompactKeywordTrie::build(
    &[
        b"token",
        b"secret",
        b"session",
        b"sp_dc",
        b"connect.sid",
        b"sid",
        b"JSESSIONID",
        b"PHPSESSID",
        b"ASP.NET_SessionId",
        b".AspNetCore.Cookies",
    ],
    false,
);

pub(crate) static SESSION_SUFFIX_TRIE: CompactKeywordTrie<160> = CompactKeywordTrie::build(
    &[
        b"access_token",
        b"refresh_token",
        b"session_token",
        b"id_token",
        b"auth_token",
        b"accesstoken",
        b"refreshtoken",
        b"sessiontoken",
        b"idtoken",
        b"authtoken",
        b"client_secret",
        b"jwt_secret",
        b"app_secret",
        b"api_secret",
        b"clientsecret",
        b"jwtsecret",
        b"appsecret",
        b"apisecret",
        b"sessionid",
        b"session_id",
        b"session-id",
    ],
    true,
);

pub(crate) static API_KEY_SUFFIX_TRIE: CompactKeywordTrie<96> = CompactKeywordTrie::build(
    &[
        b"apikey",
        b"api_key",
        b"api-key",
        b"privatekey",
        b"private_key",
        b"private-key",
        b"secretkey",
        b"secret_key",
        b"secret-key",
        b"accesskey",
        b"access_key",
        b"access-key",
    ],
    true,
);
