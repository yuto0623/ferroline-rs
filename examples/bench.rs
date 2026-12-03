//! 読み込みとグラフ計算の時間を測る（仕様書 10 章）。
//! 使い方: cargo run --release --example bench -- <リポジトリ> [件数]

use std::time::Instant;

use ferroline::git::Repo;
use ferroline::git::ops::Order;
use ferroline::graph;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("repository path");
    let limit: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let repo = Repo::open(&path).expect("open");

    // git を 1 回起動するだけの時間（何もしないコマンドを 5 回）
    repo.run(["--version"]).expect("git");
    let t0 = Instant::now();
    for _ in 0..5 {
        repo.run(["--version"]).expect("git");
    }
    println!("git spawn {:?}", t0.elapsed() / 5);

    let t = Instant::now();
    let refs = repo.refs().expect("refs");
    let t_refs = t.elapsed();
    let commits = repo.log(limit, Order::Topo).expect("log");
    let t_log = t.elapsed();
    let status = repo.status().expect("status");
    let t_status = t.elapsed();
    let g = graph::layout(
        commits
            .iter()
            .map(|c| (c.hash.as_str(), c.parents.as_slice())),
    );
    let t_graph = t.elapsed();

    // アプリと同じく、参照・ログ・状態を同時に読んだときの時間
    let t2 = Instant::now();
    std::thread::scope(|s| {
        let a = s.spawn(|| repo.refs().expect("refs"));
        let b = s.spawn(|| repo.log(limit, Order::Topo).expect("log"));
        repo.status().expect("status");
        a.join().unwrap();
        b.join().unwrap();
    });
    let t_parallel = t2.elapsed();
    println!(
        "commits={} refs={} changes={} lanes={}\nrefs {:?} / log {:?} / status {:?} / graph {:?} (total {:?})\nparallel refs+log+status {:?}",
        commits.len(),
        refs.labels.len(),
        status.staged.len() + status.unstaged.len(),
        g.max_width,
        t_refs,
        t_log - t_refs,
        t_status - t_log,
        t_graph - t_status,
        t_graph,
        t_parallel
    );
}
