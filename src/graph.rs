//! コミットグラフのレーン割り当て（仕様書 7 章）。
//!
//! - レーンは左から並ぶ列で、それぞれ「次に来るはずのコミット」を覚えている。
//! - 上から 1 行ずつ処理し、そのコミットを待っているレーンのうち一番左に置く。
//!   ほかに待っていたレーンはそこで合流して終わる。
//! - 待っているレーンがなければ、空いている一番左のレーン（なければ右端）に置く。
//! - 第 1 親は同じレーンで続け、第 2 親以降はすでに待っているレーンへ線を引くか、新しいレーンを開く。
//! - レーンの色は開いたときに決め、そのレーンが終わるまで変えない。
//!
//! レーンは一度置いた列から動かさない（詰め直さない）ので、縦の線はまっすぐになる。

use std::collections::HashMap;

/// 行の中の 1 本の線。`from` / `to` はレーン番号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub from: usize,
    pub to: usize,
    pub color: usize,
}

/// 1 行分の描画情報。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// コミットの丸を置くレーン
    pub lane: usize,
    /// コミットの丸の色（色番号）
    pub color: usize,
    /// 行の上端から中央までの線（`from` は上端のレーン、`to` は中央のレーン）
    pub upper: Vec<Line>,
    /// 行の中央から下端までの線（`from` は中央のレーン、`to` は下端のレーン）
    pub lower: Vec<Line>,
}

impl Row {
    /// この行で使っているレーンの数（描画幅の計算用）。
    pub fn width(&self) -> usize {
        let m = self
            .upper
            .iter()
            .chain(&self.lower)
            .map(|l| l.from.max(l.to))
            .max()
            .unwrap_or(0);
        m.max(self.lane) + 1
    }
}

#[derive(Debug, Clone)]
pub struct Graph {
    pub rows: Vec<Row>,
    /// 全行の中で一番多いレーン数
    pub max_width: usize,
}

#[derive(Debug, Clone)]
struct Lane {
    waiting_for: String,
    color: usize,
}

/// コミットの並び（子が親より上）から各行の描画情報を作る。
///
/// `commits` は (ハッシュ, 親のハッシュ一覧) の並び。
pub fn layout<'a, I>(commits: I) -> Graph
where
    I: IntoIterator<Item = (&'a str, &'a [String])>,
{
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut next_color = 0usize;
    let mut rows = Vec::new();
    let mut max_width = 0;

    for (hash, parents) in commits {
        let mut row = Row::default();

        // 1. このコミットを待っているレーンを探す
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, l)| match l {
                Some(l) if l.waiting_for == hash => Some(i),
                _ => None,
            })
            .collect();

        let (lane, color) = if let Some(&first) = waiting.first() {
            let color = lanes[first].as_ref().map(|l| l.color).unwrap_or(0);
            (first, color)
        } else {
            let free = lanes
                .iter()
                .position(Option::is_none)
                .unwrap_or(lanes.len());
            let color = next_color;
            next_color += 1;
            (free, color)
        };
        if lane == lanes.len() {
            lanes.push(None);
        }
        row.lane = lane;
        row.color = color;

        // 2. 上半分の線: 通過するレーンはまっすぐ、待っていたレーンは丸へ向かう
        for (i, l) in lanes.iter().enumerate() {
            let Some(l) = l else { continue };
            if waiting.contains(&i) {
                row.upper.push(Line {
                    from: i,
                    to: lane,
                    color: l.color,
                });
            } else {
                row.upper.push(Line {
                    from: i,
                    to: i,
                    color: l.color,
                });
            }
        }
        // 合流したレーンは終わる
        for &i in &waiting {
            lanes[i] = None;
        }

        // 3. 親をレーンに割り当てる
        let mut from_node: Vec<(usize, usize)> = Vec::new(); // (レーン, 色)
        if let Some(first) = parents.first() {
            lanes[lane] = Some(Lane {
                waiting_for: first.clone(),
                color,
            });
            from_node.push((lane, color));
        }
        let mut opened: Vec<usize> = Vec::new();
        for (k, p) in parents.iter().enumerate().skip(1) {
            if parents[..k].contains(p) {
                continue;
            }
            let existing = lanes
                .iter()
                .enumerate()
                .position(|(i, l)| i != lane && matches!(l, Some(l) if &l.waiting_for == p));
            match existing {
                Some(j) => {
                    let c = lanes[j].as_ref().map(|l| l.color).unwrap_or(0);
                    from_node.push((j, c));
                }
                None => {
                    let free = lanes
                        .iter()
                        .position(Option::is_none)
                        .unwrap_or(lanes.len());
                    if free == lanes.len() {
                        lanes.push(None);
                    }
                    let c = next_color;
                    next_color += 1;
                    lanes[free] = Some(Lane {
                        waiting_for: p.clone(),
                        color: c,
                    });
                    opened.push(free);
                    from_node.push((free, c));
                }
            }
        }

        // 4. 下半分の線: 丸から出る線と、通過するレーンのまっすぐな線
        for &(to, c) in &from_node {
            row.lower.push(Line {
                from: lane,
                to,
                color: c,
            });
        }
        for (i, l) in lanes.iter().enumerate() {
            let Some(l) = l else { continue };
            if i == lane || opened.contains(&i) {
                continue;
            }
            row.lower.push(Line {
                from: i,
                to: i,
                color: l.color,
            });
        }

        // 右端の空きレーンを片付ける
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }

        max_width = max_width.max(row.width());
        rows.push(row);
    }

    Graph { rows, max_width }
}

/// ハッシュから行番号を引く表。
pub fn index_by_hash<'a>(hashes: impl IntoIterator<Item = &'a str>) -> HashMap<String, usize> {
    hashes
        .into_iter()
        .enumerate()
        .map(|(i, h)| (h.to_string(), i))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(commits: &[(&str, &[&str])]) -> Graph {
        let owned: Vec<(String, Vec<String>)> = commits
            .iter()
            .map(|(h, ps)| (h.to_string(), ps.iter().map(|p| p.to_string()).collect()))
            .collect();
        layout(owned.iter().map(|(h, ps)| (h.as_str(), ps.as_slice())))
    }

    fn lanes(g: &Graph) -> Vec<usize> {
        g.rows.iter().map(|r| r.lane).collect()
    }

    #[test]
    fn straight_line() {
        let g = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(lanes(&g), vec![0, 0, 0]);
        assert_eq!(g.max_width, 1);
        assert_eq!(g.rows[0].upper, vec![]);
        assert_eq!(
            g.rows[0].lower,
            vec![Line {
                from: 0,
                to: 0,
                color: 0
            }]
        );
        assert_eq!(g.rows[2].lower, vec![]);
    }

    #[test]
    fn branch_and_merge() {
        // m は a(第 1 親) と f(第 2 親) のマージ
        //  m
        //  |\
        //  | f
        //  a |
        //  |/
        //  r
        let g = run(&[("m", &["a", "f"]), ("f", &["r"]), ("a", &["r"]), ("r", &[])]);
        assert_eq!(lanes(&g), vec![0, 1, 0, 0]);
        // マージで第 2 親のレーンを開く
        assert_eq!(
            g.rows[0].lower,
            vec![
                Line {
                    from: 0,
                    to: 0,
                    color: 0
                },
                Line {
                    from: 0,
                    to: 1,
                    color: 1
                }
            ]
        );
        // r で 2 本が合流する
        assert_eq!(
            g.rows[3].upper,
            vec![
                Line {
                    from: 0,
                    to: 0,
                    color: 0
                },
                Line {
                    from: 1,
                    to: 0,
                    color: 1
                }
            ]
        );
        assert_eq!(g.rows[3].color, 0);
    }

    #[test]
    fn two_tips_share_parent() {
        // b1 と b2 がどちらも r から分かれている
        let g = run(&[("b1", &["r"]), ("b2", &["r"]), ("r", &[])]);
        assert_eq!(lanes(&g), vec![0, 1, 0]);
        assert_eq!(
            g.rows[1].upper,
            vec![Line {
                from: 0,
                to: 0,
                color: 0
            }]
        );
        assert_eq!(g.rows[2].upper.len(), 2);
    }

    #[test]
    fn freed_lane_is_reused() {
        // x の流れが終わった後の新しい枝先は、空いた左のレーンを使う
        let g = run(&[
            ("a", &["b"]),
            ("x", &[]),
            ("b", &["c"]),
            ("y", &["c"]),
            ("c", &[]),
        ]);
        assert_eq!(lanes(&g), vec![0, 1, 0, 1, 0]);
    }
}
