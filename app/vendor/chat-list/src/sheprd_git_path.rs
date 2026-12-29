// Sheprd c0c291e3 review/diff/parse.rs, Copyright 2026 Fabien Penso, Apache-2.0.
/// Git's C-style escapes in a quoted name: `\t`, `\n`, `\"`, `\\`, the
/// other single-letter ones, and a byte as three octal digits.
pub(super) fn unquote(quoted: &str) -> String {
    let mut bytes = Vec::with_capacity(quoted.len());
    let mut rest = quoted.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'\\' {
            bytes.push(*first);
            continue;
        }
        let [escape, tail @ ..] = rest else {
            bytes.push(b'\\');
            break;
        };
        rest = tail;
        let byte = match escape {
            b'a' => 0x07,
            b'b' => 0x08,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 0x0b,
            b'f' => 0x0c,
            b'r' => b'\r',
            b'0'..=b'3' => match rest {
                [second @ b'0'..=b'7', third @ b'0'..=b'7', tail @ ..] => {
                    rest = tail;
                    ((escape - b'0') << 6) | ((second - b'0') << 3) | (third - b'0')
                }
                _ => *escape,
            },
            other => *other,
        };
        bytes.push(byte);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
