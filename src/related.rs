//! ブランチどうしの関係の判定。画面にも git の起動にも依存しない。
//!
//! Git には「どのブランチから分かれたか」の記録がない。次の順で決める。
//!
//! 1. 使う人が直した内容
//! 2. この PC でブランチを作ったときの記録（reflog）
//! 3. ほかのブランチの先頭の上に続いていれば、そのブランチ
//! 4. どれもなければ、分かれた所を含む幹（main など）
//!
//! 幹に入っていないコミットだけを、第 1 親で辿る。取り込んだ main のコミットは第 2 親の側に
//! あるので、main を取り込んでも関係は変わらない。

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::git::lineage::Lineage;
use crate::git::{RefKind, Refs};

/// 幹のように多くの元になるブランチを選んだとき、最近動いたものだけに絞る日数。
pub const HUB_DAYS: i64 = 30;
/// 幹でなくても、直接分かれたブランチがこれより多ければ同じように絞る。
const HUB_CHILDREN: usize = 20;
const DAY: i64 = 86_400;

/// 分かれ元を決めた理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 使う人が決めた
    Fixed,
    /// ブランチを作ったときの記録
    Record,
    /// 相手の先頭の上に続いている
    OnTop,
    /// 幹から分かれている
    Trunk,
    /// 途中まで同じだが、どちらが元かは分からない
    Unsure,
    /// 選んだブランチそのもの
    Itself,
}

/// 残ったブランチの区分。画面にはこの順に並べる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Origin,
    Base,
    Child,
    Unsure,
    /// 自動では残らないが、使う人が加えた
    Added,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub group: Group,
    /// 分かれた先の、さらに先（0 から）
    pub depth: usize,
    pub why: Why,
}

/// 判定の結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub entries: Vec<Entry>,
    /// 分かれたものが多いので、最近動いたものだけに絞ったか
    pub narrowed: bool,
}

/// 直した分かれ元。値が None なら「どの作業ブランチとも関係ない」。
pub type Origins = BTreeMap<String, Option<String>>;

/// コミットの番号（`Lineage::commits` の添字）。
type Ix = usize;

struct Branch<'a> {
    name: &'a str,
    /// 幹に入っていない先頭。手元を優先し、手元が幹に入っていればリモート。すべて幹の中なら None
    tip: Option<Ix>,
    /// 手元とリモートの先頭のうち、いちばん新しい日時
    time: i64,
    /// 幹の中にある先頭（分かれた所として使う）
    merged_at: &'a str,
}

/// リポジトリ全体のブランチの関係。
pub struct Family<'a> {
    lineage: &'a Lineage,
    branches: Vec<Branch<'a>>,
    by_name: HashMap<&'a str, usize>,
    /// 第 1 親。幹の中か、履歴の始まりなら None
    parent: Vec<Option<Ix>>,
    /// このコミットを先頭とするブランチ
    tips_at: HashMap<Ix, Vec<usize>>,
    /// これより前（自分は含まない）で、いちばん近い「どれかのブランチの先頭」
    tip_below: Vec<Option<Ix>>,
    /// 第 1 親を辿って幹に入る所。つながっていなければ None
    fork: Vec<Option<&'a str>>,
    /// 幹がないリポジトリで、ほとんどのブランチが共有している部分
    common: Vec<bool>,
}

impl<'a> Family<'a> {
    pub fn new(refs: &'a Refs, lineage: &'a Lineage) -> Family<'a> {
        let commits = &lineage.commits;
        let index: HashMap<&str, Ix> = (commits.iter().enumerate())
            .map(|(i, c)| (c.hash.as_str(), i))
            .collect();
        let first = |c: Ix| commits[c].parents.first();
        let parent: Vec<Option<Ix>> = (0..commits.len())
            .map(|c| index.get(first(c)?.as_str()).copied())
            .collect();

        let mut branches: Vec<Branch<'a>> = Vec::new();
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        let mut tips_at: HashMap<Ix, Vec<usize>> = HashMap::new();
        // 手元のブランチを先に見る
        let (local, remote): (Vec<_>, Vec<_>) =
            refs.labels.iter().partition(|l| l.kind == RefKind::Branch);
        for l in local.into_iter().chain(remote) {
            let Some(name) = l.branch_key() else { continue };
            let n = *by_name.entry(name).or_insert_with(|| {
                branches.push(Branch {
                    name,
                    tip: None,
                    time: 0,
                    merged_at: &l.target,
                });
                branches.len() - 1
            });
            if let Some(&tip) = index.get(l.target.as_str()) {
                let b = &mut branches[n];
                b.tip = b.tip.or(Some(tip));
                b.time = b.time.max(commits[tip].time);
                let here = tips_at.entry(tip).or_default();
                if !here.contains(&n) {
                    here.push(n);
                }
            }
        }

        let mut tip_below = vec![None; commits.len()];
        let mut fork = vec![None; commits.len()];
        // 親は子より後ろに並んでいるので、後ろから見れば親が先に決まる
        for c in (0..commits.len()).rev() {
            match parent[c] {
                Some(p) => {
                    tip_below[c] = if tips_at.contains_key(&p) {
                        Some(p)
                    } else {
                        tip_below[p]
                    };
                    fork[c] = fork[p];
                }
                None => fork[c] = first(c).map(String::as_str),
            }
        }

        let mut common = vec![false; commits.len()];
        if lineage.trunks.is_empty() {
            let mut using = vec![0usize; commits.len()];
            for b in &branches {
                b.tip.into_iter().for_each(|t| using[t] += 1);
            }
            for c in 0..commits.len() {
                common[c] = using[c] >= 3 && using[c] * 4 >= branches.len() * 3;
                if let Some(p) = parent[c] {
                    using[p] += using[c];
                }
            }
        }
        Family {
            lineage,
            branches,
            by_name,
            parent,
            tips_at,
            tip_below,
            fork,
            common,
        }
    }

    fn is_trunk(&self, name: &str) -> bool {
        self.lineage.trunks.iter().any(|t| t.name == name)
    }

    /// `n` の先頭より前で、ほかのブランチの先頭になっているいちばん近いコミットと、そのブランチ。
    fn branch_below(&self, n: usize) -> Option<(Ix, usize)> {
        let mut at = self.tip_below[self.branches[n].tip?];
        while let Some(c) = at {
            // 手元より遅れている同じ名前のリモートブランチは飛ばす
            let others = self.tips_at[&c].iter().filter(|o| **o != n);
            if let Some(o) = others.min_by_key(|o| {
                let name = self.branches[**o].name;
                (name.len(), name)
            }) {
                return Some((c, *o));
            }
            at = self.tip_below[c];
        }
        None
    }

    /// 分かれた所を含む幹。幹とつながっていなければ None。
    fn trunk_of(&self, n: usize) -> Option<&'a str> {
        let b = &self.branches[n];
        let at = match b.tip {
            Some(tip) => self.fork[tip]?,
            None => b.merged_at,
        };
        let trunks = &self.lineage.trunks;
        let on = trunks.iter().find(|t| t.first_parents.contains(at));
        on.or(trunks.first()).map(|t| t.name.as_str())
    }

    /// 分かれ元。
    fn origin(&self, name: &str, fixed: &Origins) -> Option<(&'a str, Why)> {
        if self.is_trunk(name) {
            return None;
        }
        let n = *self.by_name.get(name)?;
        let known = |o: &str| Some(self.branches[*self.by_name.get(o)?].name);
        let fix = fixed.get(name);
        if let Some(o) = fix.and_then(|o| known(o.as_deref()?)) {
            return Some((o, Why::Fixed));
        }
        if fix.is_none() {
            if let Some(o) = self.lineage.created_from.get(name).and_then(|o| known(o)) {
                return Some((o, Why::Record));
            }
            if let Some((_, o)) = self.branch_below(n) {
                return Some((self.branches[o].name, Why::OnTop));
            }
        }
        self.trunk_of(n).map(|t| (t, Why::Trunk))
    }

    /// 選んだブランチと途中まで同じで、どちらが元か分からないブランチ。
    fn unsure(&self, base: &str, origin: Option<(&str, Why)>, fixed: &Origins) -> Vec<&'a str> {
        let Some(&n) = self.by_name.get(base) else {
            return Vec::new();
        };
        let Some(tip) = self.branches[n].tip else {
            return Vec::new();
        };
        // どの作業ブランチとも関係ないと決めたなら、もう聞かない
        if fixed.get(base) == Some(&None) {
            return Vec::new();
        }
        // 選んだブランチだけの部分。元の先頭か、みんなが共有する所まで
        let stop = self.branch_below(n).map(|(c, _)| c);
        let mut own = HashSet::new();
        let mut at = Some(tip);
        while let Some(c) = at.filter(|c| Some(*c) != stop && !self.common[*c]) {
            own.insert(c);
            at = self.parent[c];
        }
        // 元が分かっているなら、元と共有している部分は元のもの
        if let Some((o, Why::Fixed | Why::Record)) = origin {
            let mut at = self.by_name.get(o).and_then(|o| self.branches[*o].tip);
            while let Some(c) = at {
                own.remove(&c);
                at = self.parent[c];
            }
        }
        let known =
            |name: &str| fixed.contains_key(name) || self.lineage.created_from.contains_key(name);
        // 選んだブランチの部分に、どこで合流するか。親から順に決める
        let mut joins: Vec<Option<Ix>> = vec![None; self.parent.len()];
        for c in (0..self.parent.len()).rev() {
            joins[c] = if own.contains(&c) {
                Some(c)
            } else {
                self.parent[c].and_then(|p| joins[p])
            };
        }
        let mut found: Vec<&str> = (self.branches.iter().enumerate())
            .filter(|(o, b)| {
                *o != n
                    && !fixed.contains_key(b.name)
                    && !(known(base) && known(b.name))
                    && b.tip.is_some_and(|t| match joins[t] {
                        // 選んだブランチの先頭の上にあれば、分かれたもの。先頭が同じなら分からない
                        Some(j) if j == tip => t == tip,
                        j => j.is_some(),
                    })
            })
            .map(|(_, b)| b.name)
            .collect();
        found.sort();
        found
    }

    /// `base` と、その分かれ元、そこから分かれたもの。`children` が false なら分かれたものを除く。
    pub fn related(&self, base: &str, children: bool, fixed: &Origins, now: i64) -> Picks {
        let mut entries = Vec::new();
        let mut seen = HashSet::from([base]);
        let origin = self.origin(base, fixed);
        let mut up = origin;
        while let Some((name, why)) = up {
            if !seen.insert(name) {
                break;
            }
            entries.push((name, Group::Origin, 0, why));
            up = self.origin(name, fixed);
        }
        // 幹に近いものから順に並べる
        entries.reverse();
        entries.push((base, Group::Base, 0, Why::Itself));

        let mut below: HashMap<&str, Vec<(&str, Why)>> = HashMap::new();
        for b in &self.branches {
            if let Some((o, why)) = self.origin(b.name, fixed) {
                below.entry(o).or_default().push((b.name, why));
            }
        }
        below.values_mut().for_each(|v| v.sort_by_key(|(n, _)| *n));
        let direct = below.get(base).map_or(0, Vec::len);
        let hub = children && (self.is_trunk(base) || direct > HUB_CHILDREN);
        let live = |name: &str| {
            let b = &self.branches[self.by_name[name]];
            b.tip.is_some() && now - b.time <= HUB_DAYS * DAY
        };
        let mut narrowed = false;
        // (ブランチ, 深さ, 並べるか)。並べないものも、その先に動いているものがあれば辿る
        let mut stack = vec![(base, 0, false)];
        while children && let Some((from, depth, listed)) = stack.pop() {
            if listed {
                // 積んだときに重なりは除いてある
                let why = self.origin(from, fixed).map_or(Why::OnTop, |(_, why)| why);
                entries.push((from, Group::Child, depth - 1, why));
            }
            for (name, _) in below.get(from).into_iter().flatten().rev() {
                if seen.contains(name) {
                    continue;
                }
                seen.insert(name);
                let listed = !hub || live(name);
                narrowed |= !listed;
                stack.push((name, depth + usize::from(listed), listed));
            }
        }
        for name in self.unsure(base, origin, fixed) {
            if seen.insert(name) {
                entries.push((name, Group::Unsure, 0, Why::Unsure));
            }
        }
        let entry = |(name, group, depth, why): (&str, _, _, _)| Entry {
            name: name.to_string(),
            group,
            depth,
            why,
        };
        Picks {
            entries: entries.into_iter().map(entry).collect(),
            narrowed,
        }
    }
}
