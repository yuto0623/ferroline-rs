//! コミットの検索と、「履歴の帯」に出す時期ごとの集計。画面には依存しない。
//!
//! 打つたび・描くたびに全部のコミットを数え直さないよう、小文字にした文字列と時期の区切りは
//! 読み込んだときに裏で 1 回だけ作る（[`SearchIndex`]）。

use std::collections::HashMap;
use std::ops::Range;

use crate::filter::BranchFilter;
use crate::git::{Commit, Refs};

/// 帯の棒の数の上限。狭い窓でも 1 本ずつ見分けて押せる太さにする。
pub const MAX_BINS: usize = 48;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;

/// 棒 1 本分の長さの候補（短い順）。足りなければ最後のものを倍にしていく。
const UNITS: [i64; 19] = [
    MINUTE,
    5 * MINUTE,
    15 * MINUTE,
    30 * MINUTE,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    3 * DAY,
    WEEK,
    2 * WEEK,
    4 * WEEK,
    8 * WEEK,
    13 * WEEK,
    26 * WEEK,
    52 * WEEK,
];

/// 大文字と小文字を区別しないための形にする。[`find_ranges`] と同じく 1 文字ずつ変える。
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_lowercase()
    } else {
        s.chars().flat_map(char::to_lowercase).collect()
    }
}

/// `text` の中で、`folded`（[`fold`] を通した言葉）に当たる範囲。元の文字列のバイト位置で返す。
pub fn find_ranges(text: &str, folded: &str) -> Vec<Range<usize>> {
    if folded.is_empty() {
        return Vec::new();
    }
    // 小文字にすると長さの変わる文字があるので、変えたあとの位置ごとに元の文字の範囲を覚える
    let mut lower = String::with_capacity(text.len());
    let mut origin: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let before = lower.len();
        lower.extend(c.to_lowercase());
        origin.resize(origin.len() + lower.len() - before, (at, at + c.len_utf8()));
    }
    lower
        .match_indices(folded)
        .map(|(at, m)| origin[at].0..origin[at + m.len() - 1].1)
        .collect()
}

/// 読み込んだコミットの時期ごとの数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Timeline {
    /// いちばん古い日時と新しい日時（UNIX 時刻の秒）。一覧の並び順とは関係がない
    pub start: i64,
    pub end: i64,
    unit: i64,
    /// 棒ごとのコミットの数。コミットがなければ空
    pub totals: Vec<u32>,
    /// `totals` でいちばん多い数
    pub max: u32,
}

impl Timeline {
    pub fn new(times: impl Iterator<Item = i64> + Clone) -> Timeline {
        let (Some(start), Some(end)) = (times.clone().min(), times.clone().max()) else {
            return Timeline::default();
        };
        let span = end.saturating_sub(start);
        let fits = |unit: i64| span / unit < MAX_BINS as i64;
        let unit = UNITS.into_iter().find(|u| fits(*u)).unwrap_or_else(|| {
            let mut unit = UNITS[UNITS.len() - 1];
            while !fits(unit) {
                unit = unit.saturating_mul(2);
            }
            unit
        });
        let mut t = Timeline {
            start,
            end,
            unit,
            totals: vec![0; (span / unit) as usize + 1],
            max: 0,
        };
        for time in times {
            let bin = t.bin(time);
            t.totals[bin] += 1;
        }
        t.max = t.totals.iter().copied().max().unwrap_or(0);
        t
    }

    /// この日時が入る棒の番号（左が古い）。
    pub fn bin(&self, time: i64) -> usize {
        let last = self.totals.len().saturating_sub(1);
        let bin = time.saturating_sub(self.start).max(0) / self.unit.max(1);
        (bin as usize).min(last)
    }
}

/// 読み込んだコミットから 1 回だけ作るもの。
#[derive(Debug, Default)]
pub struct SearchIndex {
    /// コミットごとの、件名・作者名・メールを小文字にしてつないだもの
    texts: Vec<String>,
    pub timeline: Timeline,
}

impl SearchIndex {
    pub fn new(commits: &[Commit]) -> SearchIndex {
        SearchIndex {
            texts: commits
                .iter()
                .map(|c| {
                    // 区切りをはさみ、項目をまたいで当たらないようにする
                    fold(&format!(
                        "{}\0{}\0{}",
                        c.subject, c.author_name, c.author_email
                    ))
                })
                .collect(),
            timeline: Timeline::new(commits.iter().map(|c| c.author_time)),
        }
    }
}

/// 当たったコミット。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits {
    /// コミットの番号（一覧の上から順）
    pub commits: Vec<usize>,
    /// 棒ごとの当たりの数（`Timeline::totals` と同じ長さ）
    pub counts: Vec<u32>,
    /// 棒ごとの、一覧でいちばん上にある当たり
    first: Vec<Option<usize>>,
}

impl Hits {
    /// 件名・作者・メール・ブランチ名とタグ名は一部、ハッシュは先頭からの一致で探す。
    /// 隠しているブランチの名前では当てない（一覧にそのラベルが出ないため）。
    pub fn find(
        query: &str,
        commits: &[Commit],
        index: &SearchIndex,
        refs: &Refs,
        filter: &BranchFilter,
        index_of: &HashMap<String, usize>,
    ) -> Hits {
        let q = fold(query.trim());
        if q.is_empty() {
            return Hits::default();
        }
        let hash = q.bytes().all(|b| b.is_ascii_hexdigit());
        let mut found: Vec<usize> = (0..commits.len())
            .filter(|&i| index.texts[i].contains(&*q) || (hash && commits[i].hash.starts_with(&*q)))
            .collect();
        // ラベルの付いたコミットは少ないので、ラベルの側から引く
        let labelled = found.len();
        found.extend(
            refs.labels
                .iter()
                .filter(|l| !filter.hides(l) && fold(&l.name).contains(&*q))
                .filter_map(|l| index_of.get(&l.target).copied()),
        );
        if found.len() > labelled {
            found.sort_unstable();
            found.dedup();
        }
        let bins = index.timeline.totals.len();
        let mut hits = Hits {
            commits: found,
            counts: vec![0; bins],
            first: vec![None; bins],
        };
        for &i in &hits.commits {
            let bin = index.timeline.bin(commits[i].author_time);
            hits.counts[bin] += 1;
            hits.first[bin].get_or_insert(i);
        }
        hits
    }

    pub fn is_empty(&self) -> bool {
        self.commits.is_empty()
    }

    pub fn len(&self) -> usize {
        self.commits.len()
    }

    /// このコミットが何番目の当たりか（0 から）。
    pub fn position(&self, commit: usize) -> Option<usize> {
        self.commits.binary_search(&commit).ok()
    }

    pub fn contains(&self, commit: usize) -> bool {
        self.position(commit).is_some()
    }

    pub fn first_in(&self, bin: usize) -> Option<usize> {
        self.first.get(bin).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{RefKind, RefLabel};

    fn commit(hash: &str, subject: &str, author: &str, time: i64) -> Commit {
        Commit {
            hash: hash.into(),
            parents: Vec::new(),
            author_name: author.into(),
            author_email: format!("{hash}@example.com"),
            author_time: time,
            subject: subject.into(),
        }
    }

    fn find(query: &str, commits: &[Commit]) -> Hits {
        let index = SearchIndex::new(commits);
        let index_of = crate::graph::index_by_hash(commits.iter().map(|c| c.hash.as_str()));
        let (refs, filter) = (Refs::default(), BranchFilter::default());
        Hits::find(query, commits, &index, &refs, &filter, &index_of)
    }

    #[test]
    fn ranges_point_into_the_original_text() {
        let at = |text: &str, q: &str| -> Vec<String> {
            find_ranges(text, &fold(q))
                .into_iter()
                .map(|r| text[r].to_string())
                .collect()
        };
        assert_eq!(at("feat(Mail): mail を送る", "MAIL"), ["Mail", "mail"]);
        assert_eq!(at("予約の確認メール", "確認"), ["確認"]);
        // 「İ」は小文字にすると長くなる。前後の文字の途中で切らない
        assert_eq!(at("İİ mail", "mail"), ["mail"]);
        assert_eq!(at("aİb", "i"), ["İ"]);
        assert!(at("mail", "").is_empty());
        assert!(at("", "mail").is_empty());
    }

    #[test]
    fn finds_every_field_and_ignores_case() {
        let commits = [
            commit("abc123", "Fix Mail", "早瀬 そら", 30),
            commit("def456", "docs", "Lina Berg", 20),
            commit("0abc99", "ci", "青木", 10),
        ];
        assert_eq!(find("mail", &commits).commits, [0]);
        assert_eq!(find("  LINA ", &commits).commits, [1]);
        assert_eq!(find("そら", &commits).commits, [0]);
        assert_eq!(find("def456@", &commits).commits, [1]);
        // 件名と作者名をまたいでは当たらない
        assert!(find("docslina", &commits).is_empty());
        assert!(find("   ", &commits).is_empty());
        // ハッシュは先頭からだけ（メールにハッシュが入るので、メールのないもので確かめる）
        let mut plain = commits.clone();
        plain.iter_mut().for_each(|c| c.author_email.clear());
        assert_eq!(find("ABC", &plain).commits, [0]);
    }

    #[test]
    fn finds_branches_and_tags_once_in_list_order() {
        let commits = [
            commit("a", "x", "p", 3),
            commit("b", "mail", "p", 2),
            commit("c", "z", "p", 1),
        ];
        let label = |name: &str, target: &str| RefLabel {
            name: name.into(),
            target: target.into(),
            ..label_base()
        };
        let refs = Refs {
            labels: vec![
                label("fix/Mail", "c"),
                label("mail-2", "b"),
                label("mail-3", "gone"),
            ],
            ..Refs::default()
        };
        let index = SearchIndex::new(&commits);
        let index_of = crate::graph::index_by_hash(commits.iter().map(|c| c.hash.as_str()));
        let mut filter = BranchFilter::default();
        let hits = Hits::find("mail", &commits, &index, &refs, &filter, &index_of);
        assert_eq!(hits.commits, [1, 2]);
        // 隠したブランチの名前では当たらない
        filter.toggle(&refs.labels[0], &refs);
        let shown = Hits::find("mail", &commits, &index, &refs, &filter, &index_of);
        assert_eq!(shown.commits, [1]);
        assert_eq!((hits.position(2), hits.position(0)), (Some(1), None));
    }

    fn label_base() -> RefLabel {
        RefLabel {
            name: String::new(),
            full_name: String::new(),
            target: String::new(),
            kind: RefKind::Branch,
            upstream: None,
            track: String::new(),
            other_worktree: false,
        }
    }

    #[test]
    fn timeline_of_nothing_and_of_one() {
        let none = Timeline::new(std::iter::empty());
        assert!(none.totals.is_empty() && none.max == 0);
        assert!(find("x", &[]).is_empty());
        let one = Timeline::new([1_000].into_iter());
        assert_eq!((one.totals.as_slice(), one.max), (&[1][..], 1));
        assert_eq!((one.start, one.end), (1_000, 1_000));
        let hits = find("x", &[commit("a", "x", "p", 1_000)]);
        assert_eq!(
            (hits.counts.as_slice(), hits.first_in(0)),
            (&[1][..], Some(0))
        );
    }

    #[test]
    fn one_day_is_split_into_hours() {
        let t = Timeline::new((0..24).map(|h| h * HOUR));
        assert!((12..=MAX_BINS).contains(&t.totals.len()), "{t:?}");
        assert_eq!(t.totals.iter().sum::<u32>(), 24);
    }

    #[test]
    fn every_commit_is_in_one_bar_whatever_the_span() {
        for span in [
            1,
            59,
            60,
            DAY,
            260 * DAY,
            3_000 * DAY,
            40_000 * DAY,
            i64::MAX / 4,
        ] {
            let times: Vec<i64> = (0..101).map(|i| span / 100 * i).collect();
            let t = Timeline::new(times.iter().copied());
            assert!(t.totals.len() <= MAX_BINS, "{span}: {}", t.totals.len());
            assert_eq!(t.totals.iter().sum::<u32>(), 101, "{span}");
        }
        // 見本と同じ 9 か月弱なら 1 週間ずつ
        assert_eq!(Timeline::new([0, 257 * DAY].into_iter()).totals.len(), 37);
    }

    #[test]
    fn dates_out_of_order_go_to_the_right_bar() {
        // 一覧の順と日付の順が違う（リベースや合流のあと）
        let commits = [
            commit("a", "mail 1", "p", 10 * WEEK),
            commit("b", "other", "p", 0),
            commit("c", "mail 2", "p", 30 * WEEK),
            commit("d", "mail 3", "p", 10 * WEEK + 60),
            commit("e", "mail 4", "p", 0),
        ];
        let index = SearchIndex::new(&commits);
        let hits = find("mail", &commits);
        assert_eq!(hits.commits, [0, 2, 3, 4]);
        for &i in &hits.commits {
            let bin = index.timeline.bin(commits[i].author_time);
            let first = hits.first_in(bin).unwrap();
            assert_eq!(index.timeline.bin(commits[first].author_time), bin);
            assert!(first <= i);
        }
        let bin = index.timeline.bin(10 * WEEK);
        assert_eq!((hits.counts[bin], hits.first_in(bin)), (2, Some(0)));
        assert_eq!((hits.counts[0], hits.first_in(0)), (1, Some(4)));
        assert_eq!(index.timeline.totals[0], 2);
        assert_eq!(hits.counts.iter().sum::<u32>(), 4);
    }
}
