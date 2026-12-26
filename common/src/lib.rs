pub mod admin;
pub mod error;
pub mod user;

pub mod contest;
pub mod contestant;
pub mod fonts;
pub mod gemini;
pub mod language;
pub mod statement_version;
pub mod task;
pub mod translation;
pub mod typst_packages;
pub mod user_contest_status;

pub fn normalize_newlines(s: &str) -> String {
    if s.contains('\r') {
        s.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        s.to_owned()
    }
}

pub fn normalize_utf8_newlines(bytes: Vec<u8>) -> Vec<u8> {
    if !bytes.contains(&b'\r') {
        return bytes;
    }
    match String::from_utf8(bytes) {
        Ok(s) => normalize_newlines(&s).into_bytes(),
        Err(e) => e.into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_crlf_and_cr_to_lf() {
        assert_eq!(normalize_newlines(""), "");
        assert_eq!(normalize_newlines("a\nb\nc"), "a\nb\nc");
        assert_eq!(normalize_newlines("a\r\nb\r\nc"), "a\nb\nc");
        assert_eq!(normalize_newlines("a\rb\rc"), "a\nb\nc");
        assert_eq!(normalize_newlines("a\r\nb\rc\nd\r"), "a\nb\nc\nd\n");
        assert_eq!(normalize_newlines("\r\r\n"), "\n\n");
        assert_eq!(normalize_newlines("\n\r"), "\n\n");
        assert_eq!(normalize_newlines("\r\n\r\n"), "\n\n");
        assert_eq!(
            normalize_newlines("日本語\r\n한국어\rΕλληνικά"),
            "日本語\n한국어\nΕλληνικά"
        );
    }

    #[test]
    fn normalize_utf8_preserves_invalid_utf8_bytes() {
        assert_eq!(normalize_utf8_newlines(Vec::new()), Vec::<u8>::new());
        assert_eq!(
            normalize_utf8_newlines(b"hello\nworld".to_vec()),
            b"hello\nworld".to_vec()
        );
        assert_eq!(
            normalize_utf8_newlines(b"hello\r\nworld\r".to_vec()),
            b"hello\nworld\n".to_vec()
        );
        let invalid_no_cr = vec![0xff, b'\n', 0xfe];
        assert_eq!(
            normalize_utf8_newlines(invalid_no_cr.clone()),
            invalid_no_cr
        );
        let invalid = vec![0xff, b'\r', b'\n', 0xfe];
        assert_eq!(normalize_utf8_newlines(invalid.clone()), invalid);
    }
}
