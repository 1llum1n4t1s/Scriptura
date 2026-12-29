# 管理画面のフォント

- IBM Plex Sans JP 3.0.0（npm の `@ibm/plex-sans-jp` の `fonts/complete/woff2/hinted/` を無改変で置いたもの）。ライセンスは SIL OFL 1.1（[LICENSE.txt](LICENSE.txt)）。
- 予約名「Plex」があるため、サブセット化などの改変をしない。
- 版を替えるときは、配信 URL に入れた版も一緒に変える（`src/ui/handlers.rs`・`src/ui/mod.rs`・`src/ui/guard.rs`・`assets/ui/app.css`・`templates/ui/base.html`・`bare.html`・`tests/ui.rs`）。ブラウザーに長期間キャッシュさせているため。
