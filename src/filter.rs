//! 表示するブランチの絞り込み。画面には依存しない。
//!
//! 見た目だけの機能で、ブランチそのものには何もしない。ブランチは「リモート名を除いた名前」で
//! 覚え、`feature/x` を隠すと、同じ名前のリモートブランチ（`origin/feature/x`）も一緒に隠す。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::git::{RefKind, RefLabel, Refs};

/// リポジトリごとの絞り込み。`state.json` にこの形のまま保存する。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BranchFilter {
    /// このブランチだけを表示する（あるときは `hidden` を使わない）
    only: Option<String>,
    /// 隠しているブランチ
    hidden: BTreeSet<String>,
}

/// 絞り込みに使う名前。リモートブランチはリモート名を除く。タグには使わない。
fn key(label: &RefLabel) -> Option<&str> {
    match label.kind {
        RefKind::Branch => Some(&label.name),
        RefKind::Remote { .. } => label.remote_branch_name(),
        RefKind::Tag { .. } => None,
    }
}

fn all_names(refs: &Refs) -> BTreeSet<&str> {
    refs.labels.iter().filter_map(key).collect()
}

impl BranchFilter {
    /// 絞り込んでいるか。
    pub fn is_active(&self) -> bool {
        self.only.is_some() || !self.hidden.is_empty()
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
            None => self.hidden.contains(name),
        }
    }

    /// このラベルを隠しているか。タグは隠さない。
    pub fn hides(&self, label: &RefLabel) -> bool {
        key(label).is_some_and(|k| self.hides_name(k))
    }

    /// このラベルのブランチだけを表示する。
    pub fn show_only(&mut self, label: &RefLabel) {
        if let Some(k) = key(label) {
            *self = BranchFilter {
                only: Some(k.to_string()),
                hidden: BTreeSet::new(),
            };
        }
    }

    /// 隠す・表示するを切り替える。1 本だけの表示からは、今の見え方のまま
    /// 「それ以外を隠している」に変えてから切り替える。
    pub fn toggle(&mut self, label: &RefLabel, refs: &Refs) {
        let Some(k) = key(label) else { return };
        if let Some(only) = self.only.take() {
            self.hidden = all_names(refs)
                .into_iter()
                .filter(|n| *n != only)
                .map(str::to_string)
                .collect();
        }
        if !self.hidden.remove(k) {
            self.hidden.insert(k.to_string());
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
        if self.hidden.contains(old) {
            self.hidden.insert(new.to_string());
        }
    }

    /// もうないブランチを外す。1 本だけ表示していたブランチが消えたら、すべて表示に戻る。
    pub fn prune(&mut self, refs: &Refs) {
        if !self.is_active() {
            return;
        }
        let names = all_names(refs);
        if self.only.as_deref().is_some_and(|o| !names.contains(o)) {
            self.only = None;
        }
        self.hidden.retain(|h| names.contains(h.as_str()));
    }

    /// 一覧の起点にするブランチと、隠しているブランチのコミット。
    ///
    /// `include_remotes` が false なら、リモートブランチは起点にしない。ただし、リモートにしか
    /// ないブランチを 1 本だけ表示しているときは、それを出す。
    pub fn tips<'a>(&self, refs: &'a Refs, include_remotes: bool) -> Tips<'a> {
        let (hidden, shown): (Vec<_>, Vec<_>) = refs
            .labels
            .iter()
            .filter(|l| !matches!(l.kind, RefKind::Tag { .. }))
            .partition(|l| self.hides(l));
        let local = shown.iter().any(|l| l.kind == RefKind::Branch);
        let remotes = include_remotes || (self.only.is_some() && !local);
        let mut shown: Vec<&str> = shown
            .into_iter()
            .filter(|l| l.kind == RefKind::Branch || remotes)
            .map(|l| l.target.as_str())
            .collect();
        // ブランチにいないとき（detached HEAD）のコミットには隠す印がないので、いつも出す
        if self.only.is_none() && refs.head_branch.is_none() {
            shown.extend(refs.head.as_deref());
        }
        Tips {
            shown,
            hidden: hidden.into_iter().map(|l| l.target.as_str()).collect(),
            tags: self.only.is_none(),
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
