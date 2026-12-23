# HDR → SDR トーンマッピング比較プロトタイプ

検討内容は [`../docs/hdr-to-sdr-methods.md`](../docs/hdr-to-sdr-methods.md) を参照。

## セットアップと実行

```sh
python3 -m venv .venv
.venv/bin/pip install numpy opencv-python-headless pillow
.venv/bin/python proto/compare.py sample/hdr -o out          # 全サンプル（長辺2400pxで処理）
.venv/bin/python proto/compare.py sample/hdr/BF_00318.JPG --methods guided,llf,mertens
.venv/bin/python proto/compare.py sample/hdr --size 0        # フル解像度
python3 -m http.server 8000                               # SDR適用度スライダーを使うにはHTTP経由で開く
open http://localhost:8000/out/
```

オプション：`--size` 処理する長辺（0でフル解像度）、`--methods` 手法をカンマ区切りで指定、`--weight` ゲインマップの重み（0〜1）、`--gain-scales` ゲインを弱めたUltra HDRの倍率（既定 `0.75,0.5,0.25`、空文字で出力しない）。

ゲインを弱めたUltra HDRだけを作る場合：

```sh
.venv/bin/python proto/uhdr_write.py sample/hdr/*.JPG -o out_uhdr --scales 0.75,0.5,0.25
```

## 出力

- `out/index.html` … 比較ビューア（左右比較／単体／一覧）
  - ←→：画像切替、1-9,0：手法A切替、Space：A⇔B入替、[ ]：SDR適用度±25%、クリック：等倍表示（左右のスクロールは同期）
  - **SDR適用度**スライダー（0〜125%）：カメラのSDR（0%）と手法の結果（100%）を、明るさの段数で混ぜてブラウザ上で表示する。`file://` で開くと画素を読めないので、HTTP経由で開く
  - `original` を選ぶと元のUltra HDR JPEGを表示する（HDR対応のブラウザ・ディスプレイならHDRで見える）
- `out/<画像名>/<手法>.jpg` … 各手法の結果（sRGB, q95）
- `out/<画像名>/_contact.jpg` … 全手法の一覧画像
- `out/<画像名>/gainmap.jpg` … ゲインマップの可視化
- `out/<画像名>/uhdr_gain{75,50,25}.jpg` … ゲインを弱めたUltra HDR JPEG（下記）
- `out/<画像名>/mertens_uhdr.jpg` … 露出合成の結果をベースにし、元のHDRを再現するゲインマップを付けたUltra HDR JPEG（下記）

## ファイル構成

| ファイル | 内容 |
|---|---|
| `uhdr.py` | Ultra HDRのデコード（MPFからゲインマップを探し、XMPの`hdrgm`メタデータを読んでHDRを復元） |
| `tmo.py` | トーンマッピング手法の実装（`OPERATORS` に登録） |
| `uhdr_encode.py` | Ultra HDRのエンコーダ（任意のSDRベースと目標HDRからゲインマップを計算し、XMP / ISO 21496-1 / MPF を付けて書き出す） |
| `uhdr_write.py` | Ultra HDRのゲインを弱めて書き出す（メタデータだけを書き換える） |
| `compare.py` | 一括処理、一覧画像とビューアの生成 |
| `viewer.html` | ビューアのテンプレート |

## Sigma BF のサンプルから分かったこと

- ベース画像は sRGB（ICCなし）で、ゲインマップは**RGB 3チャンネル**・縦横1/2解像度。
- メタデータは XMP `hdrgm` と ISO 21496-1 の両方が入っている。`Gamma=1`、`OffsetSDR/HDR=1/64`。
- ヘッドルームは画像ごとに **1.2〜2.6段**（約2.3〜6倍）と小さめ。

## 実装している手法

| id | 内容 |
|---|---|
| `camera_sdr` | カメラのSDRベース画像（基準） |
| `linear_scale` / `clip` | 単純に縮小／クリップ（基準） |
| `reinhard`, `drago`, `hable`, `hable_rgb`, `aces`, `agx` | グローバルカーブ。中間グレー(0.18)を保ち、ピークを白に合わせて正規化 |
| `bt2390` | BT.2390 EETF（膝点以下はそのまま）。maxRGBに適用 |
| `guided`, `guided_strong` | ガイデッドフィルタでベース／ディテールを分離。ベースはHable、ディテールは×1.3／×1.6 |
| `llf` | Local Laplacian Filter（Paris 2011の高速版）。縮小して処理し、ガイデッドフィルタで拡大 |
| `mertens` | HDRから 0 / −h/2 / −h EV の仮想露出を作って露出合成 |
| `gainmask` | Hable ＋ ゲインマップが大きい領域だけ局所コントラストを強調 |
| `fp_shadow` | カメラのSDRの暗部だけを締めて、初代 fp のJPEGに近づける（HDRは使わない）。カーブは公開されている fp と BF / fp II の比較画像3例からの概算。アプリの fp Style と同じ |
| `clear` | `fp_shadow`（影がもともと深い写真では弱める）＋ ゲインマップの局所的な変化を明部に戻す。中間調まで圧縮された写真（黒背景の明るい被写体など）では、戻す範囲を中間調まで自動で広げる。アプリの Clear と同じ |
| `clear_white` | `clear` ＋ 最も明るい部分が白に届いていなければ最大0.35段持ち上げる（比較用。空の色が淡くなるため不採用） |

色の扱いは、輝度にカーブをかけてRGB比を保ち、必要な分だけ輝度方向へ脱飽和して色域に収める方式（`tmo.reapply_color`）が基本。

パラメータは各関数の引数で、`OPERATORS` にバリエーションを追加すれば比較対象が増える。

## ゲインを弱めたUltra HDR（`uhdr_gain*`）

- ゲインは段数（log2）でk倍にする。XMPの `GainMapMin/Max`・`HDRCapacityMin/Max` と、ISO 21496-1 の alternate headroom・gain map min/max の両方を書き換える。
- 結果のHDRは `(SDR + o) · boost^k − o` になり、明るさの持ち上げ幅がどこでも k 倍の段数になる。表示側が重み `w = k` で表示した場合と同じ。
- 画素データ（ベース画像とゲインマップ）は再エンコードしないので劣化しない。ずれたMPFのサイズとオフセットは直す。
- Apple ImageIO（`CIImage` の `expandToHDR`）でISOゲインマップとして認識され、kが小さいほどピークが下がることを確認済み。

## 任意のSDRをベースにしたUltra HDR（`<手法>_uhdr`）

- `--strengths`（既定 `0.25,0.5,0.75,1.0,1.25`）：HDRの強さ。カメラのゲイン（段数）をk倍にしたHDRを目標にして `<手法>_uhdr_h<K>.jpg` を出力する。ベースは常にその手法の100%の結果
- `--uhdr-from`（既定 `mertens`、カンマ区切りで複数指定可）で選んだ手法のSDR結果をベース画像にする。
- 元のHDRを再現するゲインマップ `G = log2((HDR + 1/64) / (ベース + 1/64))` を RGB 3チャンネルで計算する。計算には、エンコードしたあとデコードし直したベースを使う。
- 範囲は全チャンネル共通の min/max、`Gamma=1`、オフセットは 1/64。ヘッドルームは元のファイルの値を引き継ぐ。
- ゲインマップは既定でフル解像度（`--gm-scale 1`）。半分の解像度（`2`）だと、露出合成で強くなった局所コントラストの境界で再現誤差が大きくなる（p99誤差：フル解像度0.08段、半分0.22段。ファイルは約1.7倍）。
- 構成はカメラの出力と同じ：主画像に XMP（`hdrgm:Version` と GContainer）、ISO 21496-1 のバージョン、MPF。ゲインマップ画像に XMP の `hdrgm` 一式と ISO 21496-1 のメタデータ一式。
- 確認：自前のデコーダでのHDR再現誤差は、全13枚で平均約0.02段、p99が0.1段未満。Apple の `expandToHDR` で描画したHDRと元ファイルのHDRとの差は平均約0.08〜0.1段（SDRだけの場合は0.35〜0.65段）。
- 処理は `--size` の解像度で行う（既定は長辺2400px）。フル解像度で作るときは `--size 0`。

## Rust版の確認（`cargo build --release` の後に）

```sh
# プロトタイプ（out/<画像>/<手法>.jpg）と Rust版の出力を比べる（2400px、13枚 × 3手法）
.venv/bin/python proto/parity_rs.py

# libultrahdr で Rust版の出力を読めるか、HDRが一致するかを確かめる（brew install libultrahdr が必要）
.venv/bin/python proto/conformance.py            # 2400px、手法を変えたものだけ
.venv/bin/python proto/conformance.py --size 0   # フル解像度、HDRの強さだけ変えたものも含む
```
