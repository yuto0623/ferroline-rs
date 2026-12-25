//! UTF-8 でない文字（Shift_JIS・EUC-JP）を、画面に出すために読む。
//!
//! 読んだ文字は見せるだけに使う。ステージするときは、もとのバイト列をそのまま使う。

use std::borrow::Cow;

use encoding_rs::{EUC_JP, Encoding, SHIFT_JIS};

/// 1 つのファイルの文字の読み方。
#[derive(Debug, Clone, Copy, Default)]
pub struct Reader(Option<&'static Encoding>);

impl Reader {
    /// UTF-8 として読めない行をすべて見て決める。どれとしても読めなければ、読めない所だけを
    /// 「�」にする。
    pub fn of<'a>(lines: impl Iterator<Item = &'a [u8]> + Clone) -> Reader {
        let mut odd = lines.filter(|l| std::str::from_utf8(l).is_err()).peekable();
        if odd.peek().is_none() {
            return Reader(None);
        }
        let reads = |e: &'static Encoding| {
            let mut lines = odd.clone();
            lines.all(|l| {
                e.decode_without_bom_handling_and_without_replacement(l)
                    .is_some()
            })
        };
        // EUC-JP の文は Shift_JIS の半角カナとしても読めてしまうので、先に試す
        Reader([EUC_JP, SHIFT_JIS].into_iter().find(|e| reads(e)))
    }

    pub fn read<'a>(&self, line: &'a [u8]) -> Cow<'a, str> {
        match (std::str::from_utf8(line), self.0) {
            (Ok(s), _) => Cow::Borrowed(s),
            (Err(_), Some(e)) => e.decode_without_bom_handling(line).0,
            (Err(_), None) => String::from_utf8_lossy(line),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    fn read(line: &[u8]) -> String {
        Reader::of([line].into_iter()).read(line).into_owned()
    }

    #[test]
    fn japanese_encodings_are_told_apart() {
        assert_eq!(read("予約".as_bytes()), "予約");
        assert_eq!(read(b"\x97\x5c\x96\xf1 ok"), "予約 ok");
        assert_eq!(read(b"\xcd\xbd\xcc\xf3 ok"), "予約 ok");
        assert_eq!(read(b"a\xff\xffb"), "a\u{fffd}\u{fffd}b");
    }

    #[test]
    fn utf8_lines_stay_as_they_are_beside_others() {
        // 文字コードを変えたときの差分には、両方の行がある
        let lines: [&[u8]; 2] = [b"\x97\x5c", "予".as_bytes()];
        let r = Reader::of(lines.into_iter());
        assert_eq!(
            (r.read(lines[0]), r.read(lines[1])),
            ("予".into(), "予".into())
        );
    }
}
