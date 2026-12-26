//! 身代わりの `gh`。テストと画面の確認で、GitHub につながずに本物の代わりに動かす。
//!
//! 自分の隣の `fake_gh` フォルダを見る。`list.json`（一覧）か `<番号>.json`（1 件）を返し、
//! `error.txt`（1 行目が終了コード、残りがエラーの文）があれば失敗する。`wait.txt`（ミリ秒）の
//! 間は待ち、子も 1 つ起動しておく（途中でやめたとき、まとめて止まるかを見るため）。
//! 呼ばれた引数は `calls.log` に残す。

use std::io::Write as _;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "sleep") {
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let me = std::env::current_exe().unwrap();
    let dir = me.with_file_name("fake_gh");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let field = |name: &str| {
        let key = format!("{name}=");
        args.iter()
            .find_map(|a| a.strip_prefix(key.as_str()).map(str::to_string))
    };
    let log = std::fs::File::options()
        .append(true)
        .create(true)
        .open(dir.join("calls.log"));
    if let Ok(mut log) = log {
        let leaks = ["GH_DEBUG", "DEBUG"]
            .iter()
            .any(|v| std::env::var_os(v).is_some());
        let _ = writeln!(log, "{leaks} {}", args.join(" "));
    }
    // 読むだけの問い合わせのほかは断る
    if args[..4.min(args.len())] != ["api", "graphql", "--hostname", "github.com"]
        || !field("query").is_some_and(|q| q.starts_with("query("))
    {
        eprintln!("fake_gh: unexpected call");
        std::process::exit(1);
    }
    if let Some(ms) = read("wait.txt").and_then(|s| s.trim().parse().ok()) {
        let mut child = std::process::Command::new(&me);
        child.arg("sleep").stdin(std::process::Stdio::null());
        let _ = child.spawn();
        std::thread::sleep(Duration::from_millis(ms));
    }
    if let Some(e) = read("error.txt") {
        let (code, message) = e.split_once('\n').unwrap_or((&e, ""));
        if let Some(body) = read("error.json") {
            println!("{body}");
        }
        eprintln!("{message}");
        std::process::exit(code.trim().parse().unwrap_or(1));
    }
    let name = field("number").unwrap_or_else(|| "list".into());
    match read(&format!("{name}.json")) {
        Some(body) => println!("{body}"),
        None => {
            println!(
                r#"{{"data":{{"viewer":{{"login":"aoki-demo"}},"repository":{{"pullRequest":null}}}},"errors":[{{"type":"NOT_FOUND","message":"Could not resolve to a PullRequest with the number of {name}."}}]}}"#
            );
            std::process::exit(1);
        }
    }
}
