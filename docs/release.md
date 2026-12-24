# リリース手順

HDR JPEG Tuner のリリースは、**バージョンのタグを push すると GitHub Actions が macOS 版と Windows 版をビルドし、下書きのリリースに付ける** 形で行う。内容を確かめてから、手で公開する（[ADR 0020](adr/0020-release-process.md)）。

```
バージョンを上げる ─▶ コミット・タグを push ─▶ Actions でビルド（署名・公証）─▶ 下書きを確認 ─▶ 公開
 scripts/set-version.mjs     v1.2.3            .github/workflows/release.yml       GitHub Releases
```

| 配布物 | 中身 |
|---|---|
| `HDR JPEG Tuner_<版>_universal.dmg` | macOS 版（Apple Silicon と Intel の両方で動く。macOS 11 以降）。Developer ID で署名し、Apple の公証済み |
| `HDR JPEG Tuner_<版>_x64-setup.exe` | Windows 版のインストーラー（ユーザーごとにインストール。管理者権限は不要）。署名なし |

このほかに、アプリの中からの更新（[ADR 0021](adr/0021-auto-update.md)）に使うファイルも付く。`HDR JPEG Tuner_<版>_universal.app.tar.gz`（macOS の更新用パッケージ。Windows はインストーラーをそのまま使う）と `latest.json`（最新版のバージョンと署名）。**どちらも消したり差し替えたりしない**こと（署名と合わなくなり、更新できなくなる）。

## 最初に一度だけ行う準備

### 1. Apple の配布用証明書を用意する

macOS 版を警告なしで開けるようにするには、Developer ID での署名と Apple の公証が必要。

1. [Apple Developer Program](https://developer.apple.com/programs/) に登録する（年会費が必要）。
2. **Developer ID Application** 証明書を作る。Xcode の「設定 → アカウント → チーム → 証明書を管理 → ＋ → Developer ID Application」で作れる。
3. キーチェーンアクセスで、作った証明書（「Developer ID Application: 名前 (チームID)」）を秘密鍵ごと `.p12` に書き出す。パスワードを付ける。
4. 署名に使う名前を確かめる：

   ```sh
   security find-identity -v -p codesigning
   # → "Developer ID Application: Your Name (ABCDE12345)"
   ```

5. 公証用に、[Apple アカウント](https://account.apple.com/) の「サインインとセキュリティ → アプリ用パスワード」で、アプリ用パスワードを作る。
6. チームID（10文字）を [Membership details](https://developer.apple.com/account#MembershipDetailsCard) で確かめる。

### 2. GitHub のシークレットに登録する

ワークフローは次の6つのシークレットを使う。1つも登録しないと、macOS 版は **署名なし** でビルドされる（警告が出る）。一部だけ登録すると、ビルドはエラーで止まる。

| シークレット | 値 |
|---|---|
| `APPLE_CERTIFICATE` | `.p12` を Base64 にした文字列（改行なし） |
| `APPLE_CERTIFICATE_PASSWORD` | `.p12` に付けたパスワード |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: Your Name (ABCDE12345)` |
| `APPLE_ID` | Apple アカウントのメールアドレス |
| `APPLE_PASSWORD` | アプリ用パスワード |
| `APPLE_TEAM_ID` | チームID |

`gh` で登録する例（値はシェルの履歴に残らないよう、入力を求められたときに貼る）：

```sh
base64 -i DeveloperID.p12 | tr -d '\n' | gh secret set APPLE_CERTIFICATE -R hisaboh/hdr-jpeg-tuner
gh secret set APPLE_CERTIFICATE_PASSWORD -R hisaboh/hdr-jpeg-tuner
gh secret set APPLE_SIGNING_IDENTITY -R hisaboh/hdr-jpeg-tuner
gh secret set APPLE_ID -R hisaboh/hdr-jpeg-tuner
gh secret set APPLE_PASSWORD -R hisaboh/hdr-jpeg-tuner
gh secret set APPLE_TEAM_ID -R hisaboh/hdr-jpeg-tuner
```

書き出した `.p12` は、登録が終わったら安全な場所に移すか消す。

### 3. アプリの更新に使う鍵を登録する

アプリの中からの更新では、パッケージが本物かを updater の鍵で確かめる（Apple の署名とは別のもの）。公開鍵は `app/src-tauri/tauri.conf.json` の `plugins.updater.pubkey` に入っている。対になる秘密鍵（パスワードなし。`~/.tauri/hdr-jpeg-tuner.key`）を、シークレット `TAURI_SIGNING_PRIVATE_KEY` に登録する。登録していないと、リリースのワークフローは最後の「Update files」でエラーになる（登録してから、そのジョブだけを走らせ直せばよい）。

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY -R hisaboh/hdr-jpeg-tuner < ~/.tauri/hdr-jpeg-tuner.key
```

**秘密鍵の控えを、パスワード管理ソフトなどの安全な場所に必ず保管する。** なくすと、すでに配ったアプリを更新できなくなる（シークレットからは取り出せない）。

## リリースのたびに行う手順

例として 0.2.0 を出す場合。

### 1. 準備

```sh
git switch main && git pull
cargo test --workspace          # samples/ の写真で往復テストも走る
```

アプリを起動し、フォルダを開く・調整する・書き出すまでを一通り確かめる。

### 2. バージョンを上げる

バージョンは [Semantic Versioning](https://semver.org/lang/ja/) に従う（1.0 までは、機能の追加や互換性のない変更で 0.x を上げ、修正だけなら 0.x.y を上げる）。バージョンは4か所に書かれているので、スクリプトでまとめて変える：

```sh
node scripts/set-version.mjs 0.2.0
git diff        # Cargo.toml, Cargo.lock, app/package.json, app/package-lock.json, tauri.conf.json
git commit -am "Release v0.2.0"
```

### 3. タグを push する

```sh
git tag v0.2.0
git push origin main v0.2.0
```

タグを push すると [Release ワークフロー](../.github/workflows/release.yml) が始まる。進み具合は `gh run watch -R hisaboh/hdr-jpeg-tuner` か、GitHub の Actions タブで見る（macOS と Windows を並行してビルドし、20〜30分ほど）。ワークフローは次のことを行う：

1. タグとバージョンが一致するかを確かめる（`set-version.mjs --check`。違えば止まる）
2. テストを走らせる
3. アプリをビルドする（macOS は Apple Silicon と Intel の両方を含むユニバーサル版）
4. macOS 版を署名し、Apple に公証を依頼して、結果を .app と .dmg の両方に添付する（シークレットがあるとき）
5. `HDR JPEG Tuner v0.2.0` という **下書き** のリリースを作り、配布物を付ける。リリースノートは前回のタグからのコミットで自動で作る
6. 両方の OS のビルドが終わったら、更新用のパッケージに署名し、`latest.json` を作って下書きに付ける（「Update files」のジョブ）

### 4. 下書きを確かめる

GitHub の Releases に下書きができる。公開する前に：

- 配布物（`.dmg` と `-setup.exe`）と、更新用のファイル（`.app.tar.gz` と `latest.json`）が付いているか。
- macOS 版をダウンロードして開き、警告なしで起動するか。ターミナルでも確かめられる：

  ```sh
  spctl --assess --type open --context context:primary-signature --verbose=4 "HDR JPEG Tuner_0.2.0_universal.dmg"
  # → accepted  source=Notarized Developer ID
  hdiutil attach "HDR JPEG Tuner_0.2.0_universal.dmg"
  spctl --assess --type execute --verbose=4 "/Volumes/HDR JPEG Tuner/HDR JPEG Tuner.app"
  # → accepted  source=Notarized Developer ID
  hdiutil detach "/Volumes/HDR JPEG Tuner"
  ```

- Windows 版を Windows で入れて起動するか（手元に Windows がなければ、少なくとも Actions のビルドが成功していること）。
- リリースノートを読みやすく直す（主な変更点を先頭に）。

### 5. 公開する

GitHub の画面で「Publish release」を押すか：

```sh
gh release edit v0.2.0 --draft=false -R hisaboh/hdr-jpeg-tuner
```

公開すると、使っている人のアプリに、次の起動から新しい版の知らせが出る。前の版のアプリを起動し、「更新して再起動」で更新できることを確かめる。公開した最新のリリースに `latest.json` がないと、知らせは出ない。

## ワークフローを試す（お試し実行）

タグもリリースも作らずに、ワークフローだけを試せる。ワークフローを変えたときや、シークレットを登録したあとの確認に使う。

```sh
gh workflow run release.yml -R hisaboh/hdr-jpeg-tuner --ref main -f dry-run=true
gh run watch -R hisaboh/hdr-jpeg-tuner
gh run download -R hisaboh/hdr-jpeg-tuner      # できたインストーラーを手元に取ってくる
```

GitHub の Actions タブの「Release → Run workflow」でも、「dry-run」にチェックを入れて走らせられる。指定したブランチの最新のコミットをビルドし、テスト・ビルド・（シークレットがあれば）署名と公証まで、本番と同じことを行う。違いは次の3つ：

- タグとバージョンの一致を確かめない。
- できたものを、リリースではなくワークフローの成果物（Artifacts、90日で消える）に置く。
- 更新用のパッケージには、本番の鍵ではなくその場で作った鍵で署名する。`latest.json` の作り方は試せるが、`TAURI_SIGNING_PRIVATE_KEY` の値が正しいかは確かめられない（本番では、アプリに入っている公開鍵と合わなければエラーで止まる）。

## うまくいかなかったとき

- **macOS のジョブが始まらずに打ち切られた**（「The job was not acquired by Runner of type hosted even after multiple attempts」と出て、15分ほどで取り消しになる）：GitHub 側の macOS のビルド用マシンが混んでいて、割り当てられなかった。設定やコードの問題ではなく、ワークフローの待ち時間の設定（`timeout-minutes`）でも防げない。Actions タブでその実行を開き「Re-run failed jobs」を押すか、次のコマンドで、失敗したジョブだけを走らせ直す。Windows 版はやり直さなくてよい。

  ```sh
  gh run rerun <実行ID> --failed -R hisaboh/hdr-jpeg-tuner
  ```

- **ビルドが失敗した**：原因を直してコミットし、タグを付け直す。

  ```sh
  gh release delete v0.2.0 --yes -R hisaboh/hdr-jpeg-tuner   # 下書きがあれば消す
  git push origin --delete v0.2.0 && git tag -d v0.2.0
  git tag v0.2.0 && git push origin v0.2.0
  ```

  コードを変えずにもう一度走らせるだけなら、Actions タブで失敗したジョブを「Re-run」するか、「Run workflow」に既存のタグ名を入れる。
- **タグとバージョンが一致しない**：`node scripts/set-version.mjs <版>` を忘れている。上と同じ手順で、バージョンを上げたコミットにタグを付け直す。
- **公証で失敗する**：シークレットの値（特に `APPLE_SIGNING_IDENTITY` の綴りと、アプリ用パスワード）を確かめる。Apple 側の詳しい理由は、ローカルで `xcrun notarytool history --apple-id … --team-id …` で見られる。
- **公開したあとで問題が見つかった**：公開したリリースやタグは消さず、修正版（0.2.1）を出す。

## 手元でのビルド

配布物と同じ形を手元で作るとき（署名と公証はしない。macOS では仮の署名になり、自分の Mac でだけ開ける）：

```sh
cd app
npm run bundle                    # .app と .dmg（今の Mac の CPU 向け）
# → target/release/bundle/macos/HDR JPEG Tuner.app
#   target/release/bundle/dmg/HDR JPEG Tuner_<版>_aarch64.dmg
```

ふだんの動作確認には、パッケージを作らない `npm run build`（`target/release/h2s-app`）か `npm run dev` を使う。

## 利用者に伝えること

- **Windows**：インストーラーに署名していないので、初回は「Windows によって PC が保護されました」と出る。「詳細情報 → 実行」で入れられる。WebView2 がない PC では、インストール中に取得する。
- **macOS**：macOS 11 以降。HDR の表示には HDR 対応の画面が必要。
