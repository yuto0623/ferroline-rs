//! 表示するブランチの絞り込み。画面には依存しない。
//!
//! 見た目だけの機能で、ブランチそのものには何もしない。ブランチは「リモート名を除いた名前」で
//! 覚え、`feature/x` を隠すと、同じ名前のリモートブランチ（`origin/feature/x`）も一緒に隠す。
//!
//! どれを残すかを自動で決めるのが `Rule`。手で隠した分（`hidden`）は、その結果からさらに除く。

use std::collections::{BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::git::lineage::Lineage;
use crate::git::squash::Unmerged;
use crate::git::{RefKind, RefLabel, Refs};
use crate::related::{Active, Entry, Family, Group, HUB_DAYS, Left, Origins, Picks, Why};

/// リポジトリごとの絞り込み。`state.json` にこの形のまま保存する。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BranchFilter {
    /// このブランチだけを表示する（あるときは `hidden` を使わない）
    only: Option<String>,
    /// 隠しているブランチ
    hidden: BTreeSet<String>,
    /// 残すブランチを自動で決める条件（あるときは `only` を使わない）
    #[serde(skip_serializing_if = "Option::is_none")]
    rule: Option<Rule>,
    /// 条件では残らないが、加えて表示しているブランチ
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    added: BTreeSet<String>,
    /// 使う人が直した分かれ元。すべて表示に戻しても残す
    #[serde(skip_serializing_if = "Origins::is_empty")]
    origins: Origins,
    #[serde(skip)]
    picked: Picked,
    #[serde(skip)]
    landed: Landed,
}

/// 残すブランチを自動で決める条件。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Rule {
    /// `base` とつながりのあるブランチ。`children` は、そこから分かれたものも出すか
    Related { base: String, children: bool },
    /// まだ取り込まれておらず、`days` 日以内に動いたブランチ。`mine` なら自分のコミットがあるものだけ
    Active { days: u32, mine: bool },
}

/// まとめて（squash で）取り込まれたと分かっている先頭。裏で調べて渡される。
#[derive(Debug, Clone, Default)]
struct Landed(Arc<HashSet<String>>);

/// リポジトリから調べ直せるので、絞り込みの違いには数えない。
impl PartialEq for Landed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Landed {}

/// 条件から求めた結果。
#[derive(Debug, Clone, Default)]
struct Picked(Option<Arc<Found>>);

#[derive(Debug)]
struct Found {
    /// 何から求めたか。同じなら求め直さない
    key: u64,
    picks: Picks,
    kept: HashSet<String>,
    /// ブランチの名前の数（手元とリモートの同じ名前は 1 本）
    total: usize,
    rest: Vec<(String, Left)>,
    /// main など、多くのブランチの元になるブランチ
    trunks: HashSet<String>,
}

/// 結果はリポジトリから求め直せるので、条件が同じなら同じ絞り込みとみなす。
impl PartialEq for Picked {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Picked {}

/// 分かれ元の直し方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginFix {
    /// 選んだブランチから分かれた
    Child,
    /// 選んだブランチの分かれ元
    Origin,
    Unrelated,
    /// 直した内容を消して、自動に任せる
    Auto,
}

/// 条件で絞り込んだ結果の並び。
pub struct View<'a> {
    pub shown: Vec<Entry>,
    /// 隠しているブランチと、その理由。手で隠したものが先
    pub hidden: Vec<(&'a str, Left)>,
    pub narrowed: bool,
}

impl View<'_> {
    pub fn hidden_by_hand(&self) -> usize {
        self.hidden
            .iter()
            .filter(|(_, left)| *left == Left::ByHand)
            .count()
    }
}

/// 絞り込みに使う名前。タグには使わない。
fn key(label: &RefLabel) -> Option<&str> {
    label.branch_key()
}

/// ブランチの名前。手元とリモートの同じ名前は 1 つにまとめる。
pub fn all_names(refs: &Refs) -> BTreeSet<&str> {
    refs.labels.iter().filter_map(key).collect()
}

impl BranchFilter {
    /// 絞り込んでいるか。
    pub fn is_active(&self) -> bool {
        self.only.is_some() || self.rule.is_some() || !self.hidden.is_empty()
    }

    /// 覚えておくものがないか。絞り込んでいなくても、直した分かれ元は覚えておく。
    pub fn is_default(&self) -> bool {
        *self == BranchFilter::default()
    }

    pub fn rule(&self) -> Option<&Rule> {
        self.rule.as_ref()
    }

    /// 1 本だけ表示しているブランチか、つながりを見ているブランチ。
    pub fn focus(&self) -> Option<&str> {
        match &self.rule {
            Some(Rule::Related { base, .. }) => Some(base),
            Some(Rule::Active { .. }) => None,
            None => self.only(),
        }
    }

    pub fn only(&self) -> Option<&str> {
        self.only.as_deref()
    }

    /// 隠しているブランチ（1 本だけの表示では空）。
    pub fn hidden(&self) -> &BTreeSet<String> {
        &self.hidden
    }

    /// 手元のブランチ（またはリモート名を除いた名前）を隠しているか。
    pub fn hides_name(&self, name: &str) -> bool {
        match &self.only {
            Some(only) => only != name,
            None => self.hidden.contains(name) || self.left_out(name),
        }
    }

    /// 条件で残らず、加えてもいないか。結果が出るまでは、何も除かない。
    fn left_out(&self, name: &str) -> bool {
        let found = self.found();
        found.is_some_and(|f| !f.kept.contains(name) && !self.added.contains(name))
    }

    fn found(&self) -> Option<&Found> {
        self.rule.as_ref().and(self.picked.0.as_deref())
    }

    /// 手で隠したのではなく、条件で隠れているか。
    pub fn hidden_by_rule(&self, name: &str) -> bool {
        self.left_out(name) && !self.hidden.contains(name)
    }

    /// 条件で絞り込んだ結果。条件がないときと、まだ求めていないときは None。
    pub fn view(&self) -> Option<View<'_>> {
        let found = self.found()?;
        let by_hand = |name: &str| self.hidden.contains(name);
        let mut shown: Vec<Entry> = (found.picks.entries.iter())
            .filter(|e| !by_hand(&e.name))
            .cloned()
            .collect();
        let added = (self.added.iter()).filter(|n| !found.kept.contains(*n) && !by_hand(n));
        shown.extend(added.map(|n| Entry {
            name: n.clone(),
            group: Group::Added,
            depth: 0,
            why: Why::Fixed,
            time: 0,
        }));
        let left = (found.rest.iter()).filter(|(n, _)| !by_hand(n) && !self.added.contains(n));
        let hidden = (self.hidden.iter().map(|n| (n.as_str(), Left::ByHand)))
            .chain(left.map(|(n, left)| (n.as_str(), *left)))
            .collect();
        Some(View {
            shown,
            hidden,
            narrowed: found.picks.narrowed,
        })
    }

    /// `view` の、表示している数とすべての数。
    pub fn counts(&self) -> Option<(usize, usize)> {
        let found = self.found()?;
        let added = self.added.iter().filter(|n| !found.kept.contains(*n));
        let shown = (found.kept.iter().chain(added))
            .filter(|n| !self.hidden.contains(*n))
            .count();
        Some((shown, found.total))
    }

    /// `label` とつながりのあるブランチだけを表示する。手で隠した分は隠したままにする。
    pub fn show_related(&mut self, label: &RefLabel) {
        let Some(base) = key(label).map(str::to_string) else {
            return;
        };
        self.hidden.remove(&base);
        let children = match self.rule {
            Some(Rule::Related { children, .. }) => children,
            _ => true,
        };
        self.set_rule(Rule::Related { base, children });
    }

    /// 「ここから分かれたものも出す」を切り替える。
    pub fn set_children(&mut self, on: bool) {
        if let Some(Rule::Related { children, .. }) = &mut self.rule {
            *children = on;
        }
    }

    /// 今動いているブランチだけを表示する。
    pub fn show_active(&mut self) {
        if !matches!(self.rule, Some(Rule::Active { .. })) {
            let days = HUB_DAYS as u32;
            self.set_rule(Rule::Active { days, mine: false });
        }
    }

    /// 今動いているとみなす日数と、自分の分だけにするかを変える。加えたブランチはそのまま残す。
    pub fn set_active(&mut self, days: u32, mine: bool) {
        if matches!(self.rule, Some(Rule::Active { .. })) {
            self.rule = Some(Rule::Active { days, mine });
        }
    }

    /// まとめて取り込まれたと分かっている先頭を渡す。増えていれば、次の読み込みで求め直す。
    pub fn know_landed(&mut self, tips: Arc<HashSet<String>>) {
        self.landed = Landed(tips);
    }

    /// まとめて取り込まれていないか、裏で確かめたいブランチ。
    pub fn to_check(&self) -> &[Unmerged] {
        self.found().map_or(&[], |f| &f.picks.to_check)
    }

    /// main など、多くのブランチの元になるブランチ。
    pub fn trunks(&self) -> impl Iterator<Item = &str> {
        self.found()
            .into_iter()
            .flat_map(|f| f.trunks.iter().map(String::as_str))
    }

    fn set_rule(&mut self, rule: Rule) {
        self.only = None;
        self.added.clear();
        self.rule = Some(rule);
        self.picked = Picked::default();
    }

    /// すべて表示に戻す。直した分かれ元は残す。
    pub fn show_all(&mut self) {
        *self = BranchFilter {
            origins: std::mem::take(&mut self.origins),
            ..BranchFilter::default()
        };
    }

    /// つながりを見ているブランチと `name` の関係を直す。
    pub fn fix_origin(&mut self, name: &str, fix: OriginFix) {
        let Some(Rule::Related { base, .. }) = &self.rule else {
            return;
        };
        let (base, name) = (base.clone(), name.to_string());
        // 分かれ元の側にあるなら、`name` のすぐ下にあるブランチの分かれ元が `name` になっている
        let entries = self.found().map_or(&[][..], |f| &f.picks.entries);
        let below = entries.windows(2).find_map(|e| {
            let up = e[0].group == Group::Origin && e[0].name == name;
            up.then(|| e[1].name.clone())
        });
        let points_at_name = |o: Option<&Option<String>>| o == Some(&Some(name.clone()));
        match fix {
            OriginFix::Child => {
                if let Some(below) = &below
                    && points_at_name(self.origins.get(below))
                {
                    self.origins.remove(below);
                }
                self.origins.insert(name, Some(base));
            }
            OriginFix::Origin => {
                if self.origins.get(&name) == Some(&Some(base.clone())) {
                    self.origins.remove(&name);
                }
                self.origins.insert(base, Some(name));
            }
            OriginFix::Unrelated => {
                self.origins.insert(below.unwrap_or(name), None);
            }
            OriginFix::Auto => {
                if points_at_name(self.origins.get(&base)) {
                    self.origins.remove(&base);
                }
                self.origins.remove(&name);
            }
        }
    }

    /// 分かれ元を直せるブランチか。見ているブランチそのものと、main などの幹は直せない。
    pub fn can_fix_origin(&self, name: &str) -> bool {
        self.focus() != Some(name) && self.found().is_some_and(|f| !f.trunks.contains(name))
    }

    /// 残すブランチを求め直す必要があるか。
    pub fn needs_pick(&self, refs: &Refs, now: i64) -> bool {
        self.rule.is_some()
            && self
                .found()
                .is_none_or(|f| f.key != self.pick_key(refs, now))
    }

    /// 結果を決めるもの全部をまとめた値。日数で数えるので、時刻は 1 時間ごとに丸める。
    fn pick_key(&self, refs: &Refs, now: i64) -> u64 {
        let mut h = DefaultHasher::new();
        (&self.rule, &self.origins, &refs.head_branch, now / 3600).hash(&mut h);
        // 分かったものは増えるだけなので、数で見分けられる
        self.landed.0.len().hash(&mut h);
        for l in &refs.labels {
            (&l.full_name, &l.target).hash(&mut h);
        }
        h.finish()
    }

    /// 条件に合うブランチを求める。`me` は自分のメールアドレス（自分の分だけにするときに使う）。
    pub fn pick(&mut self, refs: &Refs, lineage: &Lineage, me: &str, now: i64) {
        let Some(rule) = &self.rule else { return };
        let family = Family::new(refs, lineage, &self.landed.0);
        let picks = match rule {
            Rule::Related { base, children } => family.related(base, *children, &self.origins, now),
            Rule::Active { days, mine } => family.active(
                &Active {
                    days: *days,
                    mine: mine.then_some(me),
                    current: refs.head_branch.as_deref(),
                },
                now,
            ),
        };
        let kept: HashSet<String> = picks.entries.iter().map(|e| e.name.clone()).collect();
        let names = all_names(refs);
        self.picked = Picked(Some(Arc::new(Found {
            key: self.pick_key(refs, now),
            total: names.len(),
            rest: (names.into_iter())
                .filter(|n| !kept.contains(*n))
                .map(|n| {
                    let left = picks.left.get(n).copied().unwrap_or(Left::Unrelated);
                    (n.to_string(), left)
                })
                .collect(),
            trunks: lineage.trunks.iter().map(|t| t.name.clone()).collect(),
            picks,
            kept,
        })));
    }

    /// このラベルを隠しているか。タグは隠さない。
    pub fn hides(&self, label: &RefLabel) -> bool {
        key(label).is_some_and(|k| self.hides_name(k))
    }

    /// このラベルのブランチだけを表示する。
    pub fn show_only(&mut self, label: &RefLabel) {
        if let Some(k) = key(label) {
            self.show_all();
            self.only = Some(k.to_string());
        }
    }

    /// 隠す・表示するを切り替える。1 本だけの表示からは、今の見え方のまま
    /// 「それ以外を隠している」に変えてから切り替える。条件で隠れているものは、条件に加える。
    pub fn toggle(&mut self, label: &RefLabel, refs: &Refs) {
        let Some(k) = key(label) else { return };
        if let Some(only) = self.only.take() {
            self.hidden = all_names(refs)
                .into_iter()
                .filter(|n| *n != only)
                .map(str::to_string)
                .collect();
        }
        if !self.hides_name(k) {
            self.added.remove(k);
            self.hidden.insert(k.to_string());
            return;
        }
        self.hidden.remove(k);
        if self.left_out(k) {
            self.added.insert(k.to_string());
        }
    }

    /// 隠していれば表示する。変えたら true。
    pub fn reveal(&mut self, label: &RefLabel, refs: &Refs) -> bool {
        let hides = self.hides(label);
        if hides {
            self.toggle(label, refs);
        }
        hides
    }

    /// 手元のブランチの名前を変えたとき、絞り込みを引き継ぐ。
    /// 前の名前はリモートに残ることがあるので外さない（なくなっていれば `prune` が外す）。
    pub fn rename(&mut self, old: &str, new: &str) {
        if self.only.as_deref() == Some(old) {
            self.only = Some(new.to_string());
        }
        for names in [&mut self.hidden, &mut self.added] {
            if names.contains(old) {
                names.insert(new.to_string());
            }
        }
        if let Some(Rule::Related { base, .. }) = &mut self.rule
            && base == old
        {
            *base = new.to_string();
        }
        if let Some(origin) = self.origins.get(old).cloned() {
            self.origins.insert(new.to_string(), origin);
        }
        for origin in self.origins.values_mut().flatten() {
            if origin == old {
                *origin = new.to_string();
            }
        }
    }

    /// もうないブランチを外す。1 本だけ表示していたブランチや、つながりを見ていたブランチが
    /// 消えたら、すべて表示に戻る。
    pub fn prune(&mut self, refs: &Refs) {
        if self.is_default() {
            return;
        }
        let names = all_names(refs);
        if self.only.as_deref().is_some_and(|o| !names.contains(o)) {
            self.only = None;
        }
        if let Some(Rule::Related { base, .. }) = &self.rule
            && !names.contains(base.as_str())
        {
            self.rule = None;
            self.added.clear();
        }
        self.hidden.retain(|h| names.contains(h.as_str()));
        self.added.retain(|a| names.contains(a.as_str()));
        self.origins.retain(|name, origin| {
            let exists = |n: &str| names.contains(n);
            exists(name) && origin.as_deref().is_none_or(exists)
        });
    }

    /// 一覧の起点にするブランチと、隠しているブランチのコミット。
    ///
    /// `include_remotes` が false なら、リモートブランチは起点にしない。ただし、リモートにしか
    /// ないブランチを 1 本だけ表示しているときや、そのつながりを見ているときは、それを出す。
    pub fn tips<'a>(&self, refs: &'a Refs, include_remotes: bool) -> Tips<'a> {
        let (hidden, shown): (Vec<_>, Vec<_>) = refs
            .labels
            .iter()
            .filter(|l| !matches!(l.kind, RefKind::Tag { .. }))
            .partition(|l| self.hides(l));
        let focus = self.focus();
        let local = (shown.iter()).any(|l| l.kind == RefKind::Branch && key(l) == focus);
        let mut shown: Vec<&str> = shown
            .into_iter()
            .filter(|l| {
                let focused = !local && focus.is_some() && key(l) == focus;
                l.kind == RefKind::Branch || include_remotes || focused
            })
            .map(|l| l.target.as_str())
            .collect();
        // ブランチにいないとき（detached HEAD）のコミットには隠す印がないので、いつも出す
        if self.only.is_none() && refs.head_branch.is_none() {
            shown.extend(refs.head.as_deref());
        }
        Tips {
            shown,
            hidden: hidden.into_iter().map(|l| l.target.as_str()).collect(),
            tags: self.only.is_none() && self.rule.is_none(),
        }
    }
}

/// 絞り込んで読むときの起点（コミットのハッシュ）。
#[derive(Debug, PartialEq, Eq)]
pub struct Tips<'a> {
    pub shown: Vec<&'a str>,
    pub hidden: Vec<&'a str>,
    /// 隠しているブランチにつながらないタグも起点にする
    pub tags: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(full: &str, target: &str) -> RefLabel {
        let remotes = ["origin".to_string(), "team/a".to_string()];
        let line = format!("{target}\x1f{full}\x1f\x1f\x1f\x1f\x1f");
        crate::git::parse::parse_refs(&line, &remotes).remove(0)
    }

    fn refs() -> Refs {
        Refs {
            head: Some("1".into()),
            head_branch: Some("main".into()),
            labels: vec![
                label("refs/heads/main", "1"),
                label("refs/heads/feature/x", "2"),
                label("refs/remotes/origin/feature/x", "3"),
                label("refs/remotes/team/a/feature/x", "4"),
                label("refs/remotes/origin/only-there", "5"),
                label("refs/tags/feature/x", "6"),
            ],
            ..Refs::default()
        }
    }

    #[test]
    fn hides_the_same_name_on_every_remote_but_not_tags() {
        let refs = refs();
        let mut f = BranchFilter::default();
        assert!(!f.is_active());
        // リモート側から隠しても同じ
        f.toggle(&refs.labels[3], &refs);
        let hidden: Vec<bool> = refs.labels.iter().map(|l| f.hides(l)).collect();
        assert_eq!(hidden, [false, true, true, true, false, false]);
        let tips = f.tips(&refs, true);
        assert_eq!(
            (tips.shown, tips.hidden),
            (vec!["1", "5"], vec!["2", "3", "4"])
        );
        f.toggle(&refs.labels[1], &refs);
        assert!(!f.is_active());
    }

    #[test]
    fn only_becomes_hiding_the_rest_when_toggled() {
        let refs = refs();
        let mut f = BranchFilter::default();
        f.show_only(&refs.labels[1]);
        assert_eq!(f.tips(&refs, true).shown, ["2", "3", "4"]);
        assert_eq!(f.tips(&refs, false).shown, ["2"]);
        f.toggle(&refs.labels[0], &refs);
        assert_eq!((f.only(), f.hidden().len()), (None, 1));
        assert!(f.hides_name("only-there"));
        // リモートにしかないブランチだけの表示は、リモートブランチを出さない設定でも出す
        f.show_only(&refs.labels[4]);
        assert_eq!(f.tips(&refs, false).shown, ["5"]);
    }

    #[test]
    fn vanished_and_renamed_branches() {
        let mut refs = refs();
        let mut f = BranchFilter::default();
        f.toggle(&refs.labels[1], &refs);
        f.toggle(&refs.labels[4], &refs);
        f.rename("feature/x", "feature/y");
        refs.labels.remove(4);
        refs.labels[1] = label("refs/heads/feature/y", "2");
        f.prune(&refs);
        // 手元は新しい名前、リモートは前の名前のまま隠れている
        assert_eq!(
            f.hidden().iter().collect::<Vec<_>>(),
            ["feature/x", "feature/y"]
        );

        f.show_only(&refs.labels[1]);
        f.rename("feature/y", "z");
        assert_eq!(f.only(), Some("z"));
        f.prune(&refs);
        assert!(!f.is_active(), "消えたら、すべて表示に戻る");
    }

    #[test]
    fn revealing_changes_only_hidden_ones() {
        let refs = refs();
        let mut f = BranchFilter::default();
        f.show_only(&refs.labels[1]);
        assert!(!f.reveal(&refs.labels[1], &refs));
        assert!(f.reveal(&refs.labels[0], &refs));
        assert!(!f.hides_name("main") && !f.hides_name("feature/x"));
    }

    #[test]
    fn detached_head_is_always_a_tip_unless_only_one_is_shown() {
        let mut refs = refs();
        (refs.head, refs.head_branch) = (Some("9".into()), None);
        let mut f = BranchFilter::default();
        f.toggle(&refs.labels[0], &refs);
        assert!(f.tips(&refs, true).shown.contains(&"9"));
        f.show_only(&refs.labels[0]);
        assert_eq!(f.tips(&refs, true).shown, ["1"]);
    }
}
