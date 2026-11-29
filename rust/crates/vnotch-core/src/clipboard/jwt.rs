//! Structural Base64url + depth-bounded JSON JWT validator (`ClipboardJwtValidation.cpp` parity).

const MAX_JWT_DECODED_BYTES: usize = 12_288;
const MAX_JSON_DEPTH: i32 = 16;

/// Validates three JWT segments: Base64url decoding (`<= 12 KiB`), JSON header w/ non-empty `"alg"`,
/// JSON payload object, and non-empty decoded signature.
#[must_use]
pub fn verify_jwt_segments(p0: &str, p1: &str, p2: &str) -> bool {
    let mut scratch = [0u8; MAX_JWT_DECODED_BYTES];
    let Some(h_len) = decode_base64url(p0, &mut scratch) else {
        return false;
    };
    if !is_valid_json_object(&scratch[..h_len], true) {
        return false;
    }
    let Some(p_len) = decode_base64url(p1, &mut scratch) else {
        return false;
    };
    if !is_valid_json_object(&scratch[..p_len], false) {
        return false;
    }
    decode_base64url(p2, &mut scratch).is_some_and(|sig_len| sig_len > 0)
}

const fn base64url_val(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some((b - b'A') as u32),
        b'a'..=b'z' => Some((26 + (b - b'a')) as u32),
        b'0'..=b'9' => Some((52 + (b - b'0')) as u32),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    }
}

fn decode_base64url(part: &str, out: &mut [u8]) -> Option<usize> {
    if !part.is_ascii() {
        return None;
    }
    let trimmed = part.as_bytes();
    let mut end = trimmed.len();
    while end > 0 && trimmed[end - 1] == b'=' {
        end -= 1;
    }
    let bytes = &trimmed[..end];
    if bytes.is_empty() || (bytes.len() % 4) == 1 {
        return None;
    }
    let mut i = 0usize;
    let mut w = 0usize;
    while i + 4 <= bytes.len() {
        w = decode_b64_quad(&bytes[i..i + 4], out, w)?;
        i += 4;
    }
    w = decode_b64_tail(&bytes[i..], out, w)?;
    (w > 0).then_some(w)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Base64url decoded bytes are explicitly masked to 0xFF"
)]
fn decode_b64_quad(quad: &[u8], out: &mut [u8], w: usize) -> Option<usize> {
    let v0 = base64url_val(quad[0])?;
    let v1 = base64url_val(quad[1])?;
    let v2 = base64url_val(quad[2])?;
    let v3 = base64url_val(quad[3])?;
    if w + 3 > out.len() {
        return None;
    }
    let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
    out[w] = ((triple >> 16) & 0xFF) as u8;
    out[w + 1] = ((triple >> 8) & 0xFF) as u8;
    out[w + 2] = (triple & 0xFF) as u8;
    Some(w + 3)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Base64url decoded bytes are explicitly masked to 0xFF"
)]
fn decode_b64_tail(tail: &[u8], out: &mut [u8], w: usize) -> Option<usize> {
    match tail.len() {
        0 => Some(w),
        2 => {
            let v0 = base64url_val(tail[0])?;
            let v1 = base64url_val(tail[1])?;
            if w + 1 > out.len() {
                return None;
            }
            out[w] = (((v0 << 2) | (v1 >> 4)) & 0xFF) as u8;
            Some(w + 1)
        }
        3 => {
            let v0 = base64url_val(tail[0])?;
            let v1 = base64url_val(tail[1])?;
            let v2 = base64url_val(tail[2])?;
            if w + 2 > out.len() {
                return None;
            }
            let pair = (v0 << 10) | (v1 << 4) | (v2 >> 2);
            out[w] = ((pair >> 8) & 0xFF) as u8;
            out[w + 1] = (pair & 0xFF) as u8;
            Some(w + 2)
        }
        _ => None,
    }
}

fn is_valid_json_object(raw: &[u8], require_alg: bool) -> bool {
    if raw.len() < 2 || std::str::from_utf8(raw).is_err() {
        return false;
    }
    let data = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let mut cursor = JsonCursor {
        data,
        pos: 0,
        has_non_empty_alg: false,
    };
    cursor.skip_ws();
    if cursor.data.get(cursor.pos) != Some(&b'{') || !cursor.parse_object(1) {
        return false;
    }
    cursor.skip_ws();
    if cursor.pos != cursor.data.len() {
        return false;
    }
    !require_alg || cursor.has_non_empty_alg
}

struct JsonCursor<'a> {
    data: &'a [u8],
    pos: usize,
    has_non_empty_alg: bool,
}

impl<'a> JsonCursor<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.data.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_string(&mut self) -> Option<&'a [u8]> {
        if self.data.get(self.pos) != Some(&b'"') {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        while let Some(&b) = self.data.get(self.pos) {
            self.pos += 1;
            if b == b'"' {
                return Some(&self.data[start..self.pos - 1]);
            }
            if b < 0x20 {
                return None;
            }
            if b == b'\\' && !self.consume_escape() {
                return None;
            }
        }
        None
    }

    fn consume_escape(&mut self) -> bool {
        let Some(&esc) = self.data.get(self.pos) else {
            return false;
        };
        self.pos += 1;
        match esc {
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => true,
            b'u' => {
                if self.pos + 4 > self.data.len() {
                    return false;
                }
                let ok = self.data[self.pos..self.pos + 4]
                    .iter()
                    .all(u8::is_ascii_hexdigit);
                self.pos += 4;
                ok
            }
            _ => false,
        }
    }

    fn parse_number(&mut self) -> bool {
        if self.data.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let Some(&first) = self.data.get(self.pos) else {
            return false;
        };
        if first == b'0' {
            self.pos += 1;
        } else if matches!(first, b'1'..=b'9') {
            self.consume_digits();
        } else {
            return false;
        }
        if self.data.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !self.consume_digits() {
                return false;
            }
        }
        if matches!(self.data.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.data.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.consume_digits() {
                return false;
            }
        }
        true
    }

    fn consume_digits(&mut self) -> bool {
        let start = self.pos;
        while self.data.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        self.pos > start
    }

    fn parse_value(&mut self, depth: i32) -> bool {
        if depth > MAX_JSON_DEPTH {
            return false;
        }
        self.skip_ws();
        let Some(&b) = self.data.get(self.pos) else {
            return false;
        };
        match b {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().is_some(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => self.parse_literal(),
        }
    }

    fn parse_literal(&mut self) -> bool {
        for lit in [b"true".as_slice(), b"false".as_slice(), b"null".as_slice()] {
            if self.data[self.pos..].starts_with(lit) {
                self.pos += lit.len();
                return true;
            }
        }
        false
    }

    fn parse_array(&mut self, depth: i32) -> bool {
        if depth > MAX_JSON_DEPTH || self.data.get(self.pos) != Some(&b'[') {
            return false;
        }
        self.pos += 1;
        self.skip_ws();
        if self.data.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return true;
        }
        loop {
            if !self.parse_value(depth) {
                return false;
            }
            self.skip_ws();
            match self.data.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return true;
                }
                _ => return false,
            }
        }
    }

    fn parse_object(&mut self, depth: i32) -> bool {
        if depth > MAX_JSON_DEPTH || self.data.get(self.pos) != Some(&b'{') {
            return false;
        }
        self.pos += 1;
        self.skip_ws();
        if self.data.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return true;
        }
        loop {
            self.skip_ws();
            let Some(key) = self.parse_string() else {
                return false;
            };
            self.skip_ws();
            if self.data.get(self.pos) != Some(&b':') {
                return false;
            }
            self.pos += 1;
            self.skip_ws();
            if !self.parse_member_value(depth, key) {
                return false;
            }
            self.skip_ws();
            match self.data.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return true;
                }
                _ => return false,
            }
        }
    }

    fn parse_member_value(&mut self, depth: i32, key: &[u8]) -> bool {
        if depth == 1 && key == b"alg" {
            if self.data.get(self.pos) == Some(&b'"') {
                let Some(val) = self.parse_string() else {
                    return false;
                };
                self.has_non_empty_alg = !val.is_empty();
                return true;
            }
            self.has_non_empty_alg = false;
        }
        self.parse_value(depth)
    }
}

#[cfg(test)]
mod tests {
    use super::verify_jwt_segments;

    #[test]
    fn jwt_validation_accepts_valid_and_rejects_malformed() {
        assert!(verify_jwt_segments(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "eyJzdWIiOiIxMjM0NTY3ODkwIn0",
            "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        ));
        // Empty alg
        assert!(!verify_jwt_segments("eyJhbGciOiIifQ", "eyJhIjoxfQ", "c2ln"));
        // Missing alg
        assert!(!verify_jwt_segments(
            "eyJ0eXAiOiJKV1QifQ",
            "eyJhIjoxfQ",
            "c2ln"
        ));
        // Non-JSON header
        assert!(!verify_jwt_segments("eyJub3Rqc29u", "eyJhIjoxfQ", "c2ln"));
        // 1-char signature
        assert!(!verify_jwt_segments(
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJhIjoxfQ",
            "a"
        ));
    }
}
