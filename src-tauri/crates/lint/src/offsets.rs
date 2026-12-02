//! Conversion of UTF-8 byte offsets to UTF-16 code-unit offsets (CodeMirror positions).

/// Distance in bytes between two checkpoints.
const STRIDE: usize = 512;

/// Byte → UTF-16 offset index over a string.
///
/// For ASCII text the conversion is the identity. Otherwise a checkpoint (byte offset, UTF-16
/// offset) is stored every [`STRIDE`] bytes so a lookup only scans a short slice.
pub(crate) struct Utf16Index<'a> {
    text: &'a str,
    /// `(byte offset, utf16 offset)` pairs at char boundaries, ascending. Empty for ASCII text.
    checkpoints: Vec<(usize, usize)>,
}

impl<'a> Utf16Index<'a> {
    /// Builds the index (one linear pass over the text, nothing for ASCII text).
    pub(crate) fn new(text: &'a str) -> Self {
        if text.is_ascii() {
            return Self {
                text,
                checkpoints: Vec::new(),
            };
        }
        let mut checkpoints = Vec::with_capacity(text.len() / STRIDE + 2);
        checkpoints.push((0, 0));
        let mut next = STRIDE;
        let mut u16_pos = 0usize;
        for (byte, ch) in text.char_indices() {
            if byte >= next {
                checkpoints.push((byte, u16_pos));
                next = byte + STRIDE;
            }
            u16_pos += ch.len_utf16();
        }
        Self { text, checkpoints }
    }

    /// Converts a byte offset to a UTF-16 offset. Offsets past the end are clamped to the end;
    /// offsets inside a multi-byte character are rounded down to the character start.
    pub(crate) fn to_utf16(&self, byte: usize) -> usize {
        let byte = floor_char_boundary(self.text, byte.min(self.text.len()));
        if self.checkpoints.is_empty() {
            return byte;
        }
        let idx = match self.checkpoints.binary_search_by(|(b, _)| b.cmp(&byte)) {
            Ok(i) => return self.checkpoints[i].1,
            Err(i) => i.saturating_sub(1),
        };
        let (cb, cu) = self.checkpoints[idx];
        cu + self.text[cb..byte].encode_utf16().count()
    }
}

/// Largest char boundary `<= i` (stable replacement for `str::floor_char_boundary`).
pub(crate) fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(text: &str, byte: usize) -> usize {
        text[..byte].encode_utf16().count()
    }

    #[test]
    fn ascii_identity() {
        let t = "hello world";
        let idx = Utf16Index::new(t);
        for i in 0..=t.len() {
            assert_eq!(idx.to_utf16(i), i);
        }
        assert_eq!(idx.to_utf16(100), t.len());
    }

    #[test]
    fn non_ascii_matches_naive() {
        let mut t = String::new();
        for i in 0..400 {
            t.push_str("naïve café 中文 😀 résumé ");
            t.push_str(&i.to_string());
        }
        let idx = Utf16Index::new(&t);
        for (b, _) in t.char_indices() {
            assert_eq!(idx.to_utf16(b), naive(&t, b), "at byte {b}");
        }
        assert_eq!(idx.to_utf16(t.len()), naive(&t, t.len()));
    }

    #[test]
    fn inside_char_rounds_down() {
        let t = "a😀b";
        let idx = Utf16Index::new(t);
        assert_eq!(idx.to_utf16(1), 1);
        assert_eq!(idx.to_utf16(2), 1);
        assert_eq!(idx.to_utf16(5), 3);
    }
}
