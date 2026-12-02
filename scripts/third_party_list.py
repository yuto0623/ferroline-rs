"""依存クレートのライセンス一覧（THIRD_PARTY_LICENSES.md）を作る（仕様書 12 章）。

使い方: cargo metadata --format-version 1 | python scripts/third_party_list.py > THIRD_PARTY_LICENSES.md

配布物に同梱するライセンス全文は、公開前に cargo-about などで別に作る。
"""
import json
import sys

m = json.load(sys.stdin)
pk = {p["id"]: p for p in m["packages"]}
nodes = {n["id"]: n for n in m["resolve"]["nodes"]}
root = next(p["id"] for p in m["packages"] if p["name"] == "ferroline")

# 通常の依存とビルド時の依存をたどる（開発用の依存は除く）
seen, stack = set(), [root]
while stack:
    i = stack.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] in (None, "build") for k in d["dep_kinds"]):
            stack.append(d["pkg"])
seen.discard(root)

rows = sorted((pk[i]["name"], pk[i]["version"], pk[i].get("license") or "（不明）", pk[i].get("repository") or "") for i in seen)
out = sys.stdout
out.write("# 第三者のライセンス\n\n")
out.write("Ferroline for Git は次のソフトウェアを使っています。\n\n")
out.write("## アイコン\n\n")
out.write("- Lucide（gpui-kit-assets に同梱）: ISC License（Feather 由来のアイコンは MIT License）\n\n")
out.write("## Rust のクレート\n\n")
out.write(f"`cargo metadata` から作った一覧です（{len(rows)} 件。Windows 以外向けのものも含みます）。\n\n")
out.write("| クレート | バージョン | ライセンス | リポジトリ |\n|---|---|---|---|\n")
for name, ver, lic, repo in rows:
    out.write(f"| {name} | {ver} | {lic} | {repo} |\n")
