//! Port of `tvw_engine/cipher.py`: header-string substitution table.

fn row(c: u8) -> Option<&'static [u8; 10]> {
    const DIGITS: [&[u8; 10]; 10] = [
        b"efgefgefge",
        b"fghfghfghf",
        b"ghighighig",
        b"hijhijhijh",
        b"ijaijaijai",
        b"jabjabjabj",
        b"abcabcabca",
        b"bcdbcdbcdb",
        b"cdecdecdec",
        b"defdefdefd",
    ];
    const UPPER: [&[u8; 10]; 26] = [
        b"FGHIJKLMNO",
        b"GHIJKLMNOP",
        b"HIJKLMNOPQ",
        b"IJKLMNOPQR",
        b"JKLMNOPQRS",
        b"KLMNOPQRST",
        b"LMNOPQRSTU",
        b"MNOPQRSTUV",
        b"NOPQRSTUVW",
        b"OPQRSTUVWX",
        b"PQRSTUVWXY",
        b"QRSTUVWXYZ",
        b"RSTUVWXYZA",
        b"STUVWXYZAB",
        b"TUVWXYZABC",
        b"UVWXYZABCD",
        b"VWXYZABCDE",
        b"WXYZABCDEF",
        b"XYZABCDEFG",
        b"YZABCDEFGH",
        b"ZABCDEFGHI",
        b"ABCDEFGHIJ",
        b"BCDEFGHIJK",
        b"CDEFGHIJKL",
        b"DEFGHIJKLM",
        b"EFGHIJKLMN",
    ];
    const LOWER: [&[u8; 10]; 26] = [
        b"3453453453",
        b"2342342342",
        b"1231231231",
        b"0120120120",
        b"9019019019",
        b"8908908908",
        b"7897897897",
        b"6786786786",
        b"5675675675",
        b"4564564564",
        b"vutsrqponm",
        b"wvutsrqpon",
        b"xwvutsrqpo",
        b"yxwvutsrqp",
        b"zyxwvutsrq",
        b"kzyxwvutsr",
        b"lkzyxwvuts",
        b"mlkzyxwvut",
        b"nmlkzyxwvu",
        b"onmlkzyxwv",
        b"ponmlkzyxw",
        b"qponmlkzyx",
        b"rqponmlkzy",
        b"srqponmlkz",
        b"tsrqponmlk",
        b"utsrqponml",
    ];
    match c {
        b'0'..=b'9' => Some(DIGITS[usize::from(c - b'0')]),
        b'A'..=b'Z' => Some(UPPER[usize::from(c - b'A')]),
        b'a'..=b'z' => Some(LOWER[usize::from(c - b'a')]),
        _ => None,
    }
}

pub fn decode(s: &[u8]) -> String {
    s.iter()
        .enumerate()
        .map(|(pos, &c)| {
            let out = match row(c) {
                None => c,
                Some(table) if c.is_ascii_digit() || (b'a'..=b'j').contains(&c) => table[pos % 3],
                Some(table) => table[pos % 10],
            };
            char::from(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_known_rows() {
        assert_eq!(super::decode(b"0a"), "e4");
        assert_eq!(super::decode(b"AA-z"), "FG-r");
    }
}
