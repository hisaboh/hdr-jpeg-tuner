# 0020. リリースは GitHub Actions でビルドし、下書きを確かめてから公開する

- 状態：承認
- 日付：2026-12-22

## 背景

アプリをソースからビルドしてもらうだけでは、使える人が限られる。macOS 版と Windows 版の配布物を作り、公開する手順を決める必要があった。決めることは、配布する OS、macOS の署名、ビルドする場所の3つ。

## 決定

ユーザーの指示により、次のようにする。

- **配布対象**：macOS と Windows。GitHub Releases に置く。
  - macOS：ユニバーサル版（Apple Silicon と Intel）の `.dmg`。macOS 11 以降。
  - Windows：x64 の NSIS インストーラー（ユーザーごとのインストール）。
- **macOS の署名**：Developer ID で署名し、Apple の公証を受ける。Windows は当面署名しない（SmartScreen の警告が出る）。
- **ビルドする場所**：GitHub Actions（`.github/workflows/release.yml`）。`v1.2.3` の形のタグを push するとビルドし、配布物を付けた **下書き** のリリースを作る。公開は、配布物を確かめてから手で行う。
- **バージョン**：Semantic Versioning。バージョンは `Cargo.toml`・`tauri.conf.json`・`app/package.json`（と各ロックファイル）にあるので、`scripts/set-version.mjs` でまとめて変える。ワークフローは、タグとバージョンが一致しないと止まる。

手順の詳細は [`docs/release.md`](../release.md)。

## 結果

- Apple のシークレットが未登録でもワークフローは動き、macOS 版は署名なしで作られる（証明書を用意する前に試せる）。シークレットの一部だけが登録されているときはエラーで止める。
- ワークフローの中でテストも走らせる。そのため往復テスト（`crates/h2s-core/tests/roundtrip.rs`）は、ローカルにしかない `sample/hdr/` ではなく、リポジトリにある `samples/` の写真を使うように変えた。
- アプリの識別子は、ユーザーの指示により、最初の配布の前に `local.jpegh2s.app` から **`io.github.hisaboh.hdr-jpeg-tuner`** に変えた（`.app` で終わる識別子はビルドのたびに警告が出るうえ、配布を始めると変えにくいため）。識別子を変えたので、それまでの版でアプリ内に覚えていた設定（一覧の幅、比較の表示、効果の並び順、よく使われる順の記録、折りたたんだグループ）は引き継がれない。写真ごとの設定はフォルダ内の設定ファイルにあるので影響しない。
- ライセンスは MIT とし、リポジトリに `LICENSE` を置いた。
- 未決：Apple の配布用証明書の用意とシークレットの登録（それまで macOS 版は署名なし）。Windows 版の署名。
