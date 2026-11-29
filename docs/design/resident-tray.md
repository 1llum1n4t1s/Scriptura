# 常駐（トレイ）

常駐は OS の API を直接使う（crate を足さない）。

- Windows は `Shell_NotifyIconW`、macOS は `NSStatusItem`。Linux は対応しない。
- 非常駐のセッションは 60 分で失効し、常駐は失効させない。「開く」のたびに使い捨て鍵を再発行する。
- ログオン時の常駐は Setup 版だけで既定 ON（`ui --autostart off` で OFF。保存済みの OFF は保つ）。
