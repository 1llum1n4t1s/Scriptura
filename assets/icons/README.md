# Scriptura アイコン

Grok Imagine（`grok-imagine-image-2.0`）で生成した、サファイアからシアンへ移るなめらかなガラスの文書に、琥珀色に光る大きなクリスタルのペン先を重ねたアイコンです。作者の Fumilume のクリスタル調アイコンを参照画像にして、質感と光の当て方をそろえています。背景は黒で生成し、透過にしています。生成時の全文プロンプトは [prompt.txt](prompt.txt) に保存しています。

| ファイル | 用途 |
| --- | --- |
| `scriptura.png` | 生成マスター、1024×1024、透過RGBA |
| `icon-16.png` ～ `icon-512.png` | 各表示サイズ用の透過PNG（32px 以下は余白なし） |
| `scriptura.ico` | 16・20・24・32・48・64・128・256px 入り（すべて 32bpp の BMP 形式）。Windows の実行ファイル・タスクトレイ・Velopack の Setup 向け |
| `scriptura.icns` | macOS のアプリアイコン（Velopack の `.app` / `.pkg`）向け |

Pillow で外周から黒背景を塗りつぶし判定して透過し（縁は明るさに応じた半透明）、余白を詰め（48px 以上は 1.5%、32px 以下は 0%。図柄は引き伸ばさず縮小だけ）、リサイズと ICO・ICNS への形式変換をしただけで、図柄は加工していません。

- Windows: `build.rs` が `scriptura.ico` を `RT_ICON` / `RT_GROUP_ICON` のリソースとして `scriptura.exe` に埋め込みます（Explorer・スタートメニュー・サインイン時の起動登録の表示用）。タスクトレイ（`src/ui/tray/windows.rs`）は同じ ICO を `include_bytes!` で持ち、小アイコンの寸法に最も近い画像を読みます。
- macOS: メニューバー（`src/ui/tray/macos.rs`）は `icon-32.png` を `include_bytes!` で持ち、18pt で表示します。
- 配信: `scripts/velopack/pack-windows.ps1` は `scriptura.ico`、`pack-macos.sh` は `scriptura.icns`、`pack-linux.sh` は `icon-256.png`（AppImage）を `vpk pack --icon` に渡します。
