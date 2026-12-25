//! まとめて（squash で）取り込んだブランチの見分け。
//!
//! squash で取り込むと、ブランチのコミットは main から辿れない。ブランチ全体の変更と、main の
//! 1 つのコミットの変更が同じなら、取り込んだとみなす。リポジトリには何も書き込まない。

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::process::Stdio;

use super::{GitError, GitResult, Repo, git_command};

/// 調べるブランチ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unmerged {
    /// 先頭のコミット
    pub tip: String,
    pub time: i64,
    /// 幹に入っていない部分の、すぐ手前にある幹のコミット。main を取り込んでいると 2 つ以上になる
    pub bases: Vec<String>,
}

/// 変更の中身を表す値（patch-id）。コミットの中身は変わらないので、覚えておいて使い回す。
#[derive(Debug, Default)]
pub struct PatchIds {
    /// ブランチの先頭 → 分かれた所からの変更全体。変更がなければ空
    branches: HashMap<String, String>,
    /// 幹のコミット → その変更
    trunk: HashMap<String, String>,
}

/// 調べる幹のコミットの上限。
const MAX_TRUNK: &str = "--max-count=5000";

impl Repo {
    /// `branches` のうち、幹にまとめて取り込まれたものの先頭を返す。
    pub fn squashed(
        &self,
        trunks: &[String],
        branches: &[Unmerged],
        known: &mut PatchIds,
    ) -> GitResult<HashSet<String>> {
        let Some(oldest) = branches.iter().map(|b| b.time).min() else {
            return Ok(HashSet::new());
        };
        if trunks.is_empty() {
            return Ok(HashSet::new());
        }
        // 取り込んだコミットは、ブランチの先頭より前には作れない
        let since = format!("--since={oldest}");
        let mut args = vec![
            "rev-list",
            "--first-parent",
            "--no-merges",
            MAX_TRUNK,
            &since,
        ];
        args.extend(trunks.iter().map(String::as_str));
        let landed = self.run(args)?;
        let landed: Vec<&str> = landed.lines().collect();
        if landed.is_empty() {
            return Ok(HashSet::new());
        }

        let mut input = String::new();
        let new: Vec<&Unmerged> = (branches.iter())
            .filter(|b| !known.branches.contains_key(&b.tip))
            .collect();
        for b in &new {
            let base = match &b.bases[..] {
                [] => continue, // 幹とつながっていない
                [one] => one.clone(),
                // 途中で main を取り込んだブランチ。いちばん新しい共通のコミットを git に聞く
                _ => {
                    let mut args = vec!["merge-base", b.tip.as_str()];
                    args.extend(trunks.iter().map(String::as_str));
                    self.run(args)?
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string()
                }
            };
            input += &format!("{} {base}\n", b.tip);
        }
        let trunk_new = landed.iter().filter(|c| !known.trunk.contains_key(**c));
        let trunk_new: Vec<&str> = trunk_new.copied().collect();
        trunk_new.iter().for_each(|c| input += &format!("{c}\n"));
        let mut ids = self.patch_ids(&input)?;
        for b in new {
            let id = ids.remove(&b.tip).unwrap_or_default();
            known.branches.insert(b.tip.clone(), id);
        }
        for c in trunk_new {
            let id = ids.remove(c).unwrap_or_default();
            known.trunk.insert(c.to_string(), id);
        }

        let landed: HashSet<&str> = (landed.iter())
            .filter_map(|c| Some(known.trunk.get(*c)?.as_str()))
            .filter(|id| !id.is_empty())
            .collect();
        Ok((branches.iter())
            .filter(|b| {
                known
                    .branches
                    .get(&b.tip)
                    .is_some_and(|id| landed.contains(id.as_str()))
            })
            .map(|b| b.tip.clone())
            .collect())
    }

    /// `input` の行（コミット、または「先頭 分かれた所」）ごとの変更の patch-id。
    /// 差分は大きくなりうるので、ferroline には読み込まず、git から git へ直接渡す。
    fn patch_ids(&self, input: &str) -> GitResult<HashMap<String, String>> {
        if input.is_empty() {
            return Ok(HashMap::new());
        }
        let failed = |e: std::io::Error| GitError {
            command: "git diff-tree | git patch-id".into(),
            message: e.to_string(),
        };
        let mut diff = git_command();
        diff.current_dir(self.root())
            .args(["diff-tree", "--stdin", "-r", "-p", "--root"])
            // 画像などは中身の番号で比べる。変換や外の差分ツールは通さない
            .args([
                "--full-index",
                "--no-textconv",
                "--no-ext-diff",
                "--no-renames",
            ])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut diff = diff.spawn().map_err(failed)?;
        let (stdin, stdout) = (diff.stdin.take(), diff.stdout.take());
        let mut ids = git_command();
        ids.current_dir(self.root())
            .args(["patch-id", "--stable"])
            .stdin(stdout.map_or_else(Stdio::null, Stdio::from))
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let ids = ids.spawn().map_err(failed)?;
        // 書き終わる前に出力がたまると互いに待って止まるので、書くのは別のスレッドで
        let out = std::thread::scope(|s| {
            s.spawn(|| stdin.map(|mut w| w.write_all(input.as_bytes())));
            ids.wait_with_output()
        });
        let out = out.map_err(failed)?;
        let status = diff.wait().map_err(failed)?;
        if !status.success() || !out.status.success() {
            return Err(failed(std::io::Error::other("失敗しました")));
        }
        let out = String::from_utf8_lossy(&out.stdout);
        Ok((out.lines())
            .filter_map(|l| l.split_once(' '))
            .map(|(id, commit)| (commit.trim().to_string(), id.to_string()))
            .collect())
    }
}
