# HDR Preview Spike

Tauri のウェブビューで、Ultra HDR（ゲインマップ付きJPEG）がHDRとして表示されるかを確かめるための最小アプリ。ADR [0003](../../docs/adr/0003-platform-tauri.md) の確認項目。

## 見方

- 上部に、エンジン（WebKit / WebView2）、画面がHDR対応と判定されているか、CSS `dynamic-range-limit` に対応しているかを表示する。
- 各写真を「SDRだけ」と「Ultra HDR」で並べている。HDRで表示されていれば、Ultra HDR の列だけハイライトが、上部の白い帯（SDRの白）より明るく光って見える。
- 「standard（SDRに制限）」に切り替えると、Ultra HDR の列も SDR と同じ明るさに落ちるはず（`dynamic-range-limit` が効いているかの確認）。

| 列 | 中身 |
|---|---|
| SDRだけ | カメラのSDR（ゲインマップなし） |
| Ultra HDR：元のファイル | カメラが出力したファイルそのもの（フル解像度） |
| Ultra HDR：このツールの出力 | Mertensのベース＋新しいゲインマップ（`proto/uhdr_encode.py`、2400px） |
| Ultra HDR：ゲイン50% | 元のファイルのメタデータだけ書き換えたもの（`proto/uhdr_write.py`） |
| SDRだけ：Mertens | Mertensの結果（ゲインマップなし） |

## macOS

```sh
npm install
npx tauri build --debug --no-bundle
./src-tauri/target/debug/hdr-preview-spike
```

HDR対応ディスプレイ（MacBook Pro の Liquid Retina XDR、Pro Display XDR、HDR対応の外部ディスプレイなど）で見る。

## Windows

事前に必要なもの：Rust（rustup）、Node.js、Microsoft C++ Build Tools、WebView2 ランタイム（Windows 11 には標準で入っている）。

1. 「設定 → システム → ディスプレイ」で **HDR（HDRを使用）をオン** にする。
2. このフォルダ（`ui/img` の画像を含む）を Windows にコピーし、次を実行する。

```powershell
npm install
npx tauri build --debug --no-bundle
.\src-tauri\target\debug\hdr-preview-spike.exe
```

## 比較用

同じページ（`ui/index.html`）を Safari / Chrome / Edge で直接開くと、ブラウザ単体での表示と比べられる。
