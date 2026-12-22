//! Small helpers that reproduce the Python string and number behaviour the
//! original parsers rely on (`str.split`, `str.strip`, `str.splitlines`,
//! `float()`, `int()`, text-mode decoding with `errors="ignore"`).

/// Python `str.isspace` for one character.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Python `str.split()` without arguments.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|t| !t.is_empty()).collect()
}

/// Python `str.splitlines()`.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let breaks = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if breaks {
            lines.push(&s[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
                chars.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// Python text-mode `readlines()` (universal newlines): lines end at \n, \r\n or \r.
pub fn readlines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = s.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&s[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(&s[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// `bytes.decode("utf-8", errors="ignore")`.
pub fn utf8_ignore(mut bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    loop {
        match std::str::from_utf8(bytes) {
            Ok(valid) => {
                out.push_str(valid);
                return out;
            }
            Err(error) => {
                let (valid, rest) = bytes.split_at(error.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                match error.error_len() {
                    Some(skip) => bytes = &rest[skip..],
                    None => return out,
                }
            }
        }
    }
}

/// `bytes.decode("latin1")`.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// `bytes.decode("ascii", errors="replace")`.
pub fn ascii_replace(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| if b < 128 { char::from(b) } else { '\u{FFFD}' })
        .collect()
}

/// The first `count` characters of a file opened in text mode (utf-8, errors ignored).
pub fn text_head(path: &std::path::Path, count: usize) -> Option<String> {
    use std::io::Read;
    let mut raw = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(count as u64 * 4 + 8)
        .read_to_end(&mut raw)
        .ok()?;
    let text = utf8_ignore(&raw).replace("\r\n", "\n").replace('\r', "\n");
    Some(text.chars().take(count).collect())
}

pub fn file_text(path: &std::path::Path) -> Result<String, String> {
    std::fs::read(path)
        .map(|raw| utf8_ignore(&raw))
        .map_err(|e| e.to_string())
}

fn remove_underscores(s: &str) -> Option<std::borrow::Cow<'_, str>> {
    if !s.contains('_') {
        return Some(s.into());
    }
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'_'
            && !(i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            return None;
        }
    }
    Some(s.replace('_', "").into())
}

/// Python `float(token)`.
pub fn float(s: &str) -> Option<f64> {
    let s = strip(s);
    if s.is_empty() {
        return None;
    }
    remove_underscores(s)?.parse::<f64>().ok()
}

/// Python `int(token)` (base 10).
pub fn int(s: &str) -> Option<i128> {
    let s = strip(s);
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit() || c == b'_') {
        return None;
    }
    remove_underscores(s)?.parse::<i128>().ok()
}

/// Python `str.isdigit()` for the ASCII data these formats contain.
pub fn is_digit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Python `os.path.splitext(path)[1].lower()`.
pub fn extension(path: &std::path::Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem_start = name.len() - name.trim_start_matches('.').len();
    match name[stem_start..].rfind('.') {
        Some(dot) => name[stem_start + dot..].to_lowercase(),
        None => String::new(),
    }
}

pub fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python_behaviour() {
        assert_eq!(
            splitlines("a\r\nb\rc\n\nd\x0ce"),
            ["a", "b", "c", "", "d", "e"]
        );
        assert_eq!(readlines("a\r\nb\rc\x0cd\n"), ["a", "b", "c\x0cd"]);
        assert_eq!(split(" a\t b\x1fc "), ["a", "b", "c"]);
        assert_eq!(float("1_0"), Some(10.0));
        assert_eq!(float("5.e3"), Some(5000.0));
        assert_eq!(float("1__0"), None);
        assert_eq!(float("abc"), None);
        assert_eq!(int("+0010"), Some(10));
        assert_eq!(int("1.5"), None);
        assert_eq!(utf8_ignore(b"a\xffb\xe2\x82"), "ab");
        assert_eq!(extension(std::path::Path::new("x/Board.TVW")), ".tvw");
        assert_eq!(extension(std::path::Path::new(".tvw")), "");
    }
}
