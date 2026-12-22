# 0003. macOS / Windows 共用アプリをTauriで作る

- 状態：承認
- 日付：2026-12-22

## 背景

macOS と Windows の両方で使えるアプリにしたい。候補は、Pythonのコマンドラインツール、Macアプリ（Swift）、iPhone / iPadアプリ、Webアプリ、Tauri、Electron。

[0001](0001-output-format.md) により、HDR側の見た目は「元のHDR（強さを変えたもの）を再現する」で固定。ユーザーが見た目を調整するのはSDRのベースだけで、そのプレビューは普通のSDR画像になる。

## 決定

**Tauri**（Rustのバックエンドと、OSのウェブビュー）で作る。

- 処理部分（Ultra HDRの読み書き、トーンマッピング、ゲインマップの計算）はRustで書き、GUIとコマンドラインツールで使い回せるようにする。
- Ultra HDRの読み書きは、プロトタイプのPython実装（約200行）をRustへ移植する。C++の libultrahdr をRustから呼ぶ（FFI）案も候補として残す。

## 調査結果（2026-12-22時点）

| 環境 | ウェブビュー | HDR画像（ゲインマップ）の表示 |
|---|---|---|
| macOS | WKWebView（WebKit） | Safari 26（macOS 26）からHDR画像の表示と CSS `dynamic-range-limit` に対応。Safari 27ではゲインマップの表示が改善され、RGBゲインマップの色ずれも修正された。WKWebViewで同じように動くかは公式資料に記載がない |
| Windows | WebView2（Chromium） | Edge / Chrome はv116からゲインマップ付きJPEGを最初からHDRで表示する。WebView2での対応は公式資料に記載がないが、同じChromiumなので対応している見込み。WindowsのHDR設定がオンであることが必要 |

## 結果

- 配布サイズが小さい（Electronが100MB超なのに対して数MB）。
- 両OSでウェブビューのエンジンが違うので、HDRのプレビューの見え方が違う可能性がある。
  - HDRのプレビューは仕上がり確認のための「おまけ」と位置づける。表示できなくても、ツールの中心となる機能には影響しない。
  - 表示できなかったときの対策：OSの画像ビューア（macOSのプレビュー、Windowsのフォト）に任せる。または、Rust側でHDRをSDRに落とした近似画像を表示する。
- **やること**：本格的に作り始める前に、小さなTauriアプリで、元の画像と生成したUltra HDRを `<img>` に並べ、macOS と Windows の実機HDR環境で表示を確かめる。→ macOS は確認済み（下記）。Windows は未確認。
- HDRのプレビューを両OSで必ず同じにする必要が出てきたら、Electronへの切り替えを再検討する。

## 実機での確認結果

確認用アプリ：[`spikes/hdr-preview/`](../../spikes/hdr-preview/README.md)（Tauri 2.13.1）。同じ写真を「SDRだけ」と「Ultra HDR」で並べ、CSS `dynamic-range-limit` を切り替えて目で確認した。

| 環境 | 画面のHDR判定（`dynamic-range: high`） | `dynamic-range-limit` 対応 | Ultra HDR がHDRで光る | ゲイン50%が控えめに光る | `standard` でSDRの明るさに落ちる |
|---|---|---|---|---|---|
| macOS 27.0.1 / WKWebView（2026-12-22） | はい | はい | はい | はい | はい |
| Windows / WebView2 | 未確認 | 未確認 | 未確認 | 未確認 | 未確認 |

- macOS では、Tauri のウェブビューに `<img>` で置くだけで Ultra HDR がHDRとして表示される。元のファイル、このツールの出力（新しいゲインマップ）、メタデータを書き換えたファイル（ゲイン50%）のいずれも期待どおりだった。
- `dynamic-range-limit` で、HDR表示とSDR表示を画面側から切り替えられる。HDRとSDRを見比べる機能に使える。
- Windows は、確認できる環境が無いため未確認のまま先に進む（2026-12-22）。Windows版を配る前に、HDRをオンにした実機で同じアプリを使って確認する（手順は確認用アプリのREADME）。表示できなかった場合は、上の「表示できなかったときの対策」で対応する。

## 参考

- [WebKit Features in Safari 26.0](https://webkit.org/blog/17333/webkit-features-in-safari-26-0/)
- [WebKit Features for Safari 27.0](https://webkit.org/blog/18325/webkit-features-for-safari-27-0/)
- [Which software supports display of HDR photos? (Greg Benz Photography)](https://gregbenzphotography.com/hdr-display-photo-software/)
