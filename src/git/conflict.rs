//! コンフリクトしたファイルの読み取りと、選んだ側で書き直す処理（仕様書 5.5）。
//!
//! 作業ツリーのファイルに git が書き込んだ印（`<<<<<<<` / `|||||||` / `=======` / `>>>>>>>`）を
//! 読み、共通の部分とコンフリクトの部分に分ける。

/// コンフリクトの種類（`git status` の 2 文字）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    /// UU: 両方で変更
    BothModified,
    /// AA: 両方で追加
    BothAdded,
    /// DD: 両方で削除（名前変更の衝突で起きる）
    BothDeleted,
    /// AU: 自分の側だけで追加
    AddedByUs,
    /// UA: 相手の側だけで追加
    AddedByThem,
    /// DU: 自分の側で削除、相手の側で変更
    DeletedByUs,
    /// UD: 相手の側で削除、自分の側で変更
    DeletedByThem,
}

impl ConflictKind {
    pub fn from_xy(x: char, y: char) -> Option<ConflictKind> {
        Some(match (x, y) {
            ('U', 'U') => ConflictKind::BothModified,
            ('A', 'A') => ConflictKind::BothAdded,
            ('D', 'D') => ConflictKind::BothDeleted,
            ('A', 'U') => ConflictKind::AddedByUs,
            ('U', 'A') => ConflictKind::AddedByThem,
            ('D', 'U') => ConflictKind::DeletedByUs,
            ('U', 'D') => ConflictKind::DeletedByThem,
            _ => return None,
        })
    }

    /// 中身を行ごとに選べる（両方の側にファイルがある）か。
    pub fn has_both_sides(self) -> bool {
        matches!(self, ConflictKind::BothModified | ConflictKind::BothAdded)
    }
}

/// どちらの側を使うか（ファイル全体）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// 自分（HEAD、`--ours`）
    Ours,
    /// 相手（取り込もうとしている側、`--theirs`）
    Theirs,
}

/// コンフリクト 1 か所の選び方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    Ours,
    Theirs,
    /// 自分 → 相手の順に両方
    OursThenTheirs,
    /// 相手 → 自分の順に両方
    TheirsThenOurs,
}

/// コンフリクト 1 か所。各部分は行の並び（改行を含む）のまま持つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    pub ours: Vec<String>,
    /// diff3 形式のときの共通の祖先
    pub base: Option<Vec<String>>,
    pub theirs: Vec<String>,
    /// `<<<<<<<` の後ろの名前（例: `HEAD`）
    pub ours_label: String,
    /// `>>>>>>>` の後ろの名前（例: `feature`）
    pub theirs_label: String,
    /// 印を含めた元の行（選んでいないときはこのまま残す）
    raw: Vec<String>,
    /// ファイルの中で `<<<<<<<` がある行（0 始まり）
    pub start_line: usize,
}

impl ConflictBlock {
    /// 自分の行のファイル内の行番号（0 始まり）の始まり。
    pub fn ours_first_line(&self) -> usize {
        self.start_line + 1
    }

    /// 相手の行のファイル内の行番号（0 始まり）の始まり。
    pub fn theirs_first_line(&self) -> usize {
        let base = self.base.as_ref().map_or(0, |b| b.len() + 1);
        self.start_line + 1 + self.ours.len() + base + 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// コンフリクトしていない部分。`first_line` はファイル内の行番号（0 始まり）
    Common {
        lines: Vec<String>,
        first_line: usize,
    },
    Conflict(ConflictBlock),
}

/// 印で分けたファイル。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConflictFile {
    pub segments: Vec<Segment>,
}

impl ConflictFile {
    pub fn blocks(&self) -> impl Iterator<Item = &ConflictBlock> {
        self.segments.iter().filter_map(|s| match s {
            Segment::Conflict(b) => Some(b),
            Segment::Common { .. } => None,
        })
    }

    pub fn conflict_count(&self) -> usize {
        self.blocks().count()
    }

    /// 選んだとおりに書き直した中身。`picks` の i 番目が i 番目のコンフリクトの選び方で、
    /// None（または足りない分）は印ごとそのまま残す。
    pub fn resolve(&self, picks: &[Option<Pick>]) -> String {
        let mut out = String::new();
        let mut i = 0;
        for s in &self.segments {
            match s {
                Segment::Common { lines, .. } => lines.iter().for_each(|l| out.push_str(l)),
                Segment::Conflict(b) => {
                    let parts: Vec<&Vec<String>> = match picks.get(i).copied().flatten() {
                        Some(Pick::Ours) => vec![&b.ours],
                        Some(Pick::Theirs) => vec![&b.theirs],
                        Some(Pick::OursThenTheirs) => vec![&b.ours, &b.theirs],
                        Some(Pick::TheirsThenOurs) => vec![&b.theirs, &b.ours],
                        None => vec![&b.raw],
                    };
                    for p in parts {
                        for l in p {
                            out.push_str(l);
                        }
                        // 最後の行に改行がないまま次をつなげると 1 行にくっつくので補う
                        if picks.get(i).copied().flatten().is_some()
                            && p.last().is_some_and(|l| !l.ends_with('\n'))
                        {
                            out.push_str(line_ending(&self.segments));
                        }
                    }
                    i += 1;
                }
            }
        }
        out
    }
}

/// ファイルで使われている改行（CRLF が 1 つでもあれば CRLF）。
fn line_ending(segments: &[Segment]) -> &'static str {
    let crlf = segments.iter().any(|s| match s {
        Segment::Common { lines, .. } => lines.iter().any(|l| l.ends_with("\r\n")),
        Segment::Conflict(b) => b.raw.iter().any(|l| l.ends_with("\r\n")),
    });
    if crlf { "\r\n" } else { "\n" }
}

/// 行が `marker`（7 文字）で始まる印なら、その後ろの名前を返す。
fn marker<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    let l = line.trim_end_matches(['\n', '\r']);
    let rest = l.strip_prefix(mark)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ')
    }
}

/// 中身に git の印が残っているか。
pub fn has_markers(text: &str) -> bool {
    parse_conflicts(text).conflict_count() > 0
}

/// 作業ツリーのファイルの中身を、共通の部分とコンフリクトの部分に分ける。
/// 閉じていない印は、ふつうの行として扱う。
pub fn parse_conflicts(text: &str) -> ConflictFile {
    enum State {
        Common,
        Ours,
        Base,
        Theirs,
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut segments = Vec::new();
    let mut common: Vec<String> = Vec::new();
    let mut common_start = 0;
    let mut state = State::Common;
    let mut block = ConflictBlock {
        ours: Vec::new(),
        base: None,
        theirs: Vec::new(),
        ours_label: String::new(),
        theirs_label: String::new(),
        raw: Vec::new(),
        start_line: 0,
    };

    for (n, &line) in lines.iter().enumerate() {
        match state {
            State::Common => {
                if let Some(label) = marker(line, "<<<<<<<") {
                    block = ConflictBlock {
                        ours: Vec::new(),
                        base: None,
                        theirs: Vec::new(),
                        ours_label: label.to_string(),
                        theirs_label: String::new(),
                        raw: vec![line.to_string()],
                        start_line: n,
                    };
                    state = State::Ours;
                } else {
                    if common.is_empty() {
                        common_start = n;
                    }
                    common.push(line.to_string());
                }
            }
            State::Ours => {
                block.raw.push(line.to_string());
                if marker(line, "|||||||").is_some() {
                    block.base = Some(Vec::new());
                    state = State::Base;
                } else if marker(line, "=======") == Some("") {
                    state = State::Theirs;
                } else {
                    block.ours.push(line.to_string());
                }
            }
            State::Base => {
                block.raw.push(line.to_string());
                if marker(line, "=======") == Some("") {
                    state = State::Theirs;
                } else if let Some(b) = block.base.as_mut() {
                    b.push(line.to_string());
                }
            }
            State::Theirs => {
                block.raw.push(line.to_string());
                if let Some(label) = marker(line, ">>>>>>>") {
                    block.theirs_label = label.to_string();
                    if !common.is_empty() {
                        segments.push(Segment::Common {
                            lines: std::mem::take(&mut common),
                            first_line: common_start,
                        });
                    }
                    segments.push(Segment::Conflict(block.clone()));
                    state = State::Common;
                } else {
                    block.theirs.push(line.to_string());
                }
            }
        }
    }
    // 閉じていない印はふつうの行に戻す
    if !matches!(state, State::Common) {
        if common.is_empty() {
            common_start = block.start_line;
        }
        common.extend(block.raw);
    }
    if !common.is_empty() {
        segments.push(Segment::Common {
            lines: common,
            first_line: common_start,
        });
    }
    ConflictFile { segments }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "a\n<<<<<<< HEAD\nours1\nours2\n=======\ntheirs\n>>>>>>> feature\nb\n";

    #[test]
    fn parses_blocks() {
        let f = parse_conflicts(TEXT);
        assert_eq!(f.conflict_count(), 1);
        assert_eq!(f.segments.len(), 3);
        let b = f.blocks().next().unwrap();
        assert_eq!(b.ours, vec!["ours1\n", "ours2\n"]);
        assert_eq!(b.theirs, vec!["theirs\n"]);
        assert_eq!(b.ours_label, "HEAD");
        assert_eq!(b.theirs_label, "feature");
        assert_eq!(b.start_line, 1);
        assert_eq!(b.ours_first_line(), 2);
        assert_eq!(b.theirs_first_line(), 5);
        match &f.segments[2] {
            Segment::Common { first_line, .. } => assert_eq!(*first_line, 7),
            _ => panic!(),
        }
    }

    #[test]
    fn resolves_each_way() {
        let f = parse_conflicts(TEXT);
        assert_eq!(f.resolve(&[Some(Pick::Ours)]), "a\nours1\nours2\nb\n");
        assert_eq!(f.resolve(&[Some(Pick::Theirs)]), "a\ntheirs\nb\n");
        assert_eq!(
            f.resolve(&[Some(Pick::TheirsThenOurs)]),
            "a\ntheirs\nours1\nours2\nb\n"
        );
        // 選んでいなければ元のまま
        assert_eq!(f.resolve(&[None]), TEXT);
        assert_eq!(f.resolve(&[]), TEXT);
    }

    #[test]
    fn diff3_base_and_crlf() {
        let t = "<<<<<<< ours\r\nx\r\n||||||| base\r\no\r\n=======\r\ny\r\n>>>>>>> theirs\r\n";
        let f = parse_conflicts(t);
        let b = f.blocks().next().unwrap();
        assert_eq!(b.base.as_deref(), Some(&["o\r\n".to_string()][..]));
        assert_eq!(b.theirs_first_line(), 5);
        assert_eq!(f.resolve(&[Some(Pick::OursThenTheirs)]), "x\r\ny\r\n");
    }

    #[test]
    fn marker_on_last_line_without_newline() {
        let t = "<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b";
        let f = parse_conflicts(t);
        assert_eq!(f.conflict_count(), 1);
        assert_eq!(f.resolve(&[Some(Pick::OursThenTheirs)]), "x\ny\n");
    }

    #[test]
    fn unterminated_marker_is_plain_text() {
        let t = "a\n<<<<<<< HEAD\nx\n=======\ny\n";
        let f = parse_conflicts(t);
        assert_eq!(f.conflict_count(), 0);
        assert_eq!(f.resolve(&[]), t);
        assert!(!has_markers(t));
        // 7 文字より長い印は印として扱わない
        assert!(!has_markers("<<<<<<<< x\n=======\n>>>>>>> y\n"));
    }
}
