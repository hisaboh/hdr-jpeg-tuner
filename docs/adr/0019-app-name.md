# 0019. アプリ名は「HDR JPEG Tuner」にする

- 状態：承認
- 日付：2026-12-22

## 背景

開発中の仮の名前「H2S」は、何の道具か分かりにくかった。このアプリはゲインマップ付き（Ultra HDR）の JPEG だけを扱うので、JPEG 専用であることが名前から分かるようにしたい。

候補には、目的を表す名前（Afterglow、Headroom など）、JPEG を入れた名前（JPEG Afterglow、UltraJPG、HDR JPEG Tuner など）を挙げた。

## 決定

アプリ名は **HDR JPEG Tuner** とする。HDR の JPEG を調整する道具であることが、説明なしで分かるため。

- アイコン：1枚の写真を境目で分け、左をHDR（太陽が明るく輝く）、右をSDRとして見せ、下に調整用のスライダーを置く。アプリの比較表示と同じ形で、「HDRのJPEGを見比べて調整する道具」を表す。作り方は `app/icon/make_icon.py`（1024pxの元画像を作る）→ `npx tauri icon app/icon/icon-1024.png`（各サイズを作る）。
- 変えるもの：アプリの表示名（バンドル名 `HDR JPEG Tuner.app`）、ウインドウのタイトル、起動画面の見出し。
- 変えないもの：内部の識別子 `local.jpegh2s.app`（変えると、保存した画面の配置などの設定が引き継がれないため。2026-12-22、配布の前に `io.github.hisaboh.hdr-jpeg-tuner` へ変えた。[0020](0020-release-process.md)）、コマンドライン版の名前 `h2s`、設定ファイル名 `hdr2sdr.json`（2026-12-22 に `hdr-jpeg-tuner.json` へ変えた。[0013](0013-settings-storage.md) の追記）、既定の書き出し先 `<フォルダ名>_hdr2sdr`、ソースのフォルダ名。

## 結果

- 名前を見ただけで、HDR の JPEG 用の道具だと分かる。
- 内部の名前（h2s、hdr2sdr）と表示名が違うが、利用者の目に触れるのは表示名と書き出し先のフォルダ名だけである。
