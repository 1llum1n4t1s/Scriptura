---
version: 1
slug: "assets-ui-app-css"
primary_target: "assets/ui/app.css"
related_targets: ["templates/ui/base.html"]
---

# Surface brief: 管理画面（全画面）

Mode: Operate。構造は「上の帯に全行き先を常時表示。サイドペインは使わない」で確定（ユーザー指定）（見る: ホーム・リポジトリ・保守履歴 / 設定: 監視の範囲・文書・保守の実行・アプリと更新 / 点検: 診断・設定の変更履歴 / 下の帯: テーマ・表示言語・終了）。

## Direction contract

THESIS: 黒漆の面に、金粉の細線が「今ここ」と「実行中」の 2 か所だけを示す。定番の白カードと青ボタンの管理画面を拒む。

OWN-WORLD: ダークは黒漆（地 #100e0c・面 #25211d・文字 #f5eee2・罫線 #4d453c）、ライトは和紙の白と墨（地 #e8e5df・面 #fdfcfa・文字 #1b1917）。金（ダーク #d6a94f・ライト #8a6010）は現在地と実行中だけ。リンク・選択・フォーカスは藍（#9cc7ee・#1f4f7d）。失敗は朱（#ff9e8c・#a81f14）。操作部品の枠は罫線より濃く、隣の面と 3:1 以上。書体は見出し・本文・表とも IBM Plex Sans JP（同梱）。角丸 2px 以下、影・光彩・ぼかしなし。区切りは細い罫線だけ。表の列位置は言語が変わっても固定する。

STORY: 利用者は、どこで何ができるかを上の帯で即座に知り、ホームで要対応と実行中を一目で読み、次にやることへ迷わず進む。

FIRST VIEWPORT: 上に黒漆の帯（ブランドと、3 つのグループに分けた枠付きの行き先。現在地は金の 2px の枠）。本文は見出し、失敗の帯、実行中パネル（上辺に金粉の線）、最近の保守の表と「次にやること」の 2 カラム。主ボタンは文字色の反転。

FORM: 抽選の割り当て（候補 7 番）。seed:67faab1f99fc766e

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
