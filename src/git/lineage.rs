//! ブランチどうしの関係を調べるための読み取り。関係の判定は `crate::related` で行う。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, BufReader};
use std::path::Path;

use super::ops::join;
use super::parse::{RefKind, RefLabel, Refs};
use super::{GitResult, Repo};

/// 多くのブランチの元になるブランチの名前。分かれ元が決められないときは、先に書いたものを選ぶ。
const TRUNK_NAMES: [&str; 5] = ["main", "master", "develop", "dev", "staging"];

/// 「幹」（main など、多くのブランチの元になるブランチ）に入っていないコミットと、その周辺。
#[derive(Debug, Clone, Default)]
pub struct Lineage {
    pub trunks: Vec<Trunk>,
    /// どの幹からも辿れないコミット。子が親より先に並ぶ
    pub commits: Vec<OutsideCommit>,
    /// ブランチを作ったときの記録（ブランチ → 元のブランチ）。この PC で作ったものだけにある
    pub created_from: HashMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct Trunk {
    pub name: String,
    /// 第 1 親だけを辿ったコミット。幹が 2 本以上あり、どれから分かれたかを見分けるときだけ読む
    pub first_parents: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct OutsideCommit {
    pub hash: String,
    pub parents: Vec<String>,
    /// コミットした日時（UNIX 時刻、秒）
    pub time: i64,
    pub author_email: String,
}

impl RefLabel {
    /// ブランチの名前。リモートブランチはリモート名を除く。タグにはない。
    pub fn branch_key(&self) -> Option<&str> {
        match self.kind {
            RefKind::Branch => Some(&self.name),
            RefKind::Remote { .. } => self.remote_branch_name(),
            RefKind::Tag { .. } => None,
        }
    }
}

impl Repo {
    /// ブランチの関係を調べるのに要るものを読む。
    pub fn lineage(&self, refs: &Refs) -> GitResult<Lineage> {
        let trunks = self.trunk_names(refs);
        let (mut input, mut exclude) = (String::new(), String::new());
        for l in &refs.labels {
            let Some(name) = l.branch_key() else { continue };
            if trunks.iter().any(|t| t == name) {
                exclude += &format!("^{}\n", l.target);
            } else {
                input += &format!("{}\n", l.target);
            }
        }
        let several = trunks.len() > 1;
        std::thread::scope(|s| {
            let commits = s.spawn(|| {
                // 起点が 1 つもないと、git は HEAD から読んでしまう
                if input.is_empty() {
                    return Ok(Vec::new());
                }
                let args = [
                    "log",
                    "--topo-order",
                    "--format=%H%x1f%P%x1f%ct%x1f%ae",
                    "--stdin",
                ];
                let out = self.run_with_input(args, Some(&(input + &exclude)))?;
                Ok(parse_outside(&out))
            });
            let firsts: Vec<_> = trunks
                .iter()
                .map(|t| s.spawn(move || self.first_parents(refs, t, several)))
                .collect();
            let created_from = self.created_from(refs);
            Ok(Lineage {
                trunks: firsts.into_iter().map(join).collect::<GitResult<_>>()?,
                commits: join(commits)?,
                created_from,
            })
        })
    }

    /// このリポジトリの幹。名前で決め、ほかにリモートの既定のブランチも入れる。
    fn trunk_names(&self, refs: &Refs) -> Vec<String> {
        let names: HashSet<&str> = refs
            .labels
            .iter()
            .filter_map(RefLabel::branch_key)
            .collect();
        let mut trunks: Vec<String> = TRUNK_NAMES
            .iter()
            .filter(|t| names.contains(**t))
            .map(|t| t.to_string())
            .collect();
        for remote in &refs.remotes {
            let file = self.common_dir().join("refs/remotes").join(remote);
            let Ok(text) = std::fs::read_to_string(file.join("HEAD")) else {
                continue;
            };
            let prefix = format!("ref: refs/remotes/{remote}/");
            if let Some(name) = text.trim().strip_prefix(&prefix)
                && names.contains(name)
                && !trunks.iter().any(|t| t == name)
            {
                trunks.push(name.to_string());
            }
        }
        trunks
    }

    fn first_parents(&self, refs: &Refs, name: &str, read: bool) -> GitResult<Trunk> {
        let mut trunk = Trunk {
            name: name.to_string(),
            ..Trunk::default()
        };
        if read {
            let mut args = vec!["rev-list", "--first-parent"];
            let same = |l: &&RefLabel| l.branch_key() == Some(name);
            args.extend(refs.labels.iter().filter(same).map(|l| l.target.as_str()));
            let out = self.run(args)?;
            trunk.first_parents = out.lines().map(str::to_string).collect();
        }
        Ok(trunk)
    }

    /// 手元のブランチを作ったときの記録を、git を起動せずに読む。
    fn created_from(&self, refs: &Refs) -> HashMap<String, String> {
        let names: HashSet<&str> = refs
            .labels
            .iter()
            .filter_map(RefLabel::branch_key)
            .collect();
        let logs = self.common_dir().join("logs/refs/heads");
        // 「今いるブランチから作った」とだけ書かれているときに、どこにいたかを調べる
        let mut switches: Option<Vec<Switch>> = None;
        let mut found = HashMap::new();
        for l in refs.branches() {
            let Some((time, from)) = first_record(&logs.join(&l.name)) else {
                continue;
            };
            let from = if from == "HEAD" {
                let switches = switches.get_or_insert_with(|| {
                    let mut all = read_switches(&self.git_dir().join("logs/HEAD"));
                    if self.common_dir() != self.git_dir() {
                        all.extend(read_switches(&self.common_dir().join("logs/HEAD")));
                    }
                    all
                });
                // 同じ名前で作り直したことがあっても、この記録と同じときの移動だけを見る
                let made = switches
                    .iter()
                    .find(|s| s.to == l.name && (time..=time + 2).contains(&s.time));
                match made {
                    Some(s) => s.from.clone(),
                    None => continue,
                }
            } else {
                from
            };
            if let Some(from) = branch_named(&from, refs, &names)
                && from != l.name
            {
                found.insert(l.name.clone(), from.to_string());
            }
        }
        found
    }
}

/// 記録に書かれた名前（`main`、`refs/heads/main`、`origin/main` など）が指すブランチ。
fn branch_named<'a>(from: &'a str, refs: &Refs, names: &HashSet<&str>) -> Option<&'a str> {
    if let Some(name) = from.strip_prefix("refs/heads/") {
        return names.contains(name).then_some(name);
    }
    let remote = from.strip_prefix("refs/remotes/");
    if remote.is_none() && names.contains(from) {
        return Some(from);
    }
    let from = remote.unwrap_or(from);
    let mut remotes = refs.remotes.iter();
    let name = remotes.find_map(|r| from.strip_prefix(r.as_str())?.strip_prefix('/'))?;
    names.contains(name).then_some(name)
}

struct Switch {
    time: i64,
    from: String,
    to: String,
}

/// 記録の 1 行を、日時と説明に分ける。
fn split_record(line: &str) -> Option<(i64, &str)> {
    let (who, message) = line.split_once('\t')?;
    let time = who.rsplit(' ').nth(1)?.parse().ok()?;
    Some((time, message.trim_end()))
}

/// ブランチの最初の記録から、作った日時と「どこから作ったか」。
fn first_record(path: &Path) -> Option<(i64, String)> {
    let mut line = Vec::new();
    let mut file = BufReader::new(std::fs::File::open(path).ok()?);
    file.read_until(b'\n', &mut line).ok()?;
    let line = String::from_utf8_lossy(&line);
    let (time, message) = split_record(&line)?;
    let from = message.strip_prefix("branch: Created from ")?;
    Some((time, from.to_string()))
}

fn read_switches(path: &Path) -> Vec<Switch> {
    let text = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let switch = |line| {
        let (time, message) = split_record(line)?;
        let (from, to) = message
            .strip_prefix("checkout: moving from ")?
            .split_once(" to ")?;
        Some(Switch {
            time,
            from: from.to_string(),
            to: to.to_string(),
        })
    };
    text.lines().filter_map(switch).collect()
}

fn parse_outside(out: &str) -> Vec<OutsideCommit> {
    let commit = |line: &str| {
        let mut f = line.split('\x1f');
        Some(OutsideCommit {
            hash: f.next()?.to_string(),
            parents: f
                .next()?
                .split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect(),
            time: f.next()?.parse().unwrap_or(0),
            author_email: f.next()?.trim_end().to_string(),
        })
    };
    out.lines().filter_map(commit).collect()
}
