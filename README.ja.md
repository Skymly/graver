# Graver

[English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | **日本語**

[![CI](https://github.com/Skymly/graver/actions/workflows/check.yml/badge.svg)](https://github.com/Skymly/graver/actions/workflows/check.yml)

開発中の Windows 用オフライン拼音 IME です。TSF と変換エンジンは Rust、設定画面は F# と Avalonia で実装されています。

**日常利用にはまだ適していません。** COM キーイベントから候補表示・確定までの RichEdit テストは通過しましたが、スレッド内だけの登録ではシステムのキーマネージャーが最初のキーを受理しません。システム登録とメモ帳での物理キー入力は未検証です。[検証結果と制限](docs/testing/acceptance.md)を参照してください。

## 構成

| パス | 役割 |
| --- | --- |
| `crates/graver-engine` | 変換セッション管理（Windows 非依存） |
| `crates/graver-ipc` | 長さプレフィックス付きフレーミングと JSON プロトコル |
| `crates/graver-service` | ユーザーセッション内の常駐プロセス（Windows サービスではない） |
| `crates/graver-tsf` | ホストが読み込む TSF DLL（未登録） |
| `Graver.UI` | 設定ウィンドウ |

テキストサービスの CLSID は `crates/graver-tsf` に固定されています。登録完了前は変更しないでください。ユーザー別のパイプ名は `\\.\pipe\Graver.<SID>` です。テスト時は `.Test.<id>` を追加します。

## ビルド

Rust 1.98.1（両方の MSVC ターゲット）、.NET 10、Python 3.12 を使用します。検証の順序は [AGENTS.md](AGENTS.md) に記載しています。

```powershell
cargo test --workspace
dotnet build Graver.slnx
```

## 動作確認

管理者権限のない端末を 2 つ開き、順に実行します。設定は自動で読み込まれます。キーボードはインストールされません。

```powershell
cargo run -p graver-service
dotnet run --project Graver.UI
```

変換セッションは接続ごとに独立しています。TSF は `start_pinyin` を選択し、旧クライアントは `latin-buffer` を使用します。`Ctrl` や `Alt` を押しながらのキー入力はホストに返します。パイプは現在のユーザーのみに許可され、リモートクライアントは拒否されます。

全拼、5 種類の双拼配列、独自の配列を選べます。候補数（3～9）、縦横表示、11 組のあいまい検索、`gn` 補正、ページ切り替え、括弧の補完、全角入力、繁体字出力を設定できます。オフラインのテストには `xiaoCase`、URL、長文を含みます。全拼で `v(12+3)*4/2` の結果は `30` です。`v1` から `v9` で記号の一覧を開き、候補やページを移動した後に数字で選択できます。

`%LOCALAPPDATA%\Graver` に平文で保存します。定型句は `コード=順位,テキスト` 形式です。分野別辞書は全拼、単語、任意の頻度をタブで区切ります。候補の固定順を変更し、学習履歴を 1 件ずつ削除できます。学習は初期状態で無効です。JSON の移行は設定、定型句、固定候補、独自の双拼配列を置き換え、**学習を無効にします**。学習履歴、分野別辞書、ログイン時の起動設定は移行しません。[データ形式と制限](docs/architecture/overview.md)を確認し、定型句を含むファイルは安全に保管してください。

## 開発用パッケージ

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
.\tools\verify-package.ps1 -Archive .\target\Graver-dev-YYYYMMDD-HHMMSS.zip
```

実際の ZIP 名を指定し、同名の作業ディレクトリを残してください。検証では CRC、ファイル内容、DLL のアーキテクチャと COM エクスポート、[辞書の権利表記](crates/graver-engine/data/NOTICE.txt)を照合してから、展開したサービスをテストします。DLL は登録しません。パッケージは未署名です。ログイン時の起動、[登録と解除](tools/package-readme.md)、キーボードとマウスの操作は復元可能な独立した VM でのみ確認してください。[機能比較](docs/product/feature-parity.md)に検証範囲を記載しています。

## 禁止事項

`graver-tsf` に変換エンジン、Serde、Avalonia をリンクしないでください。この DLL はメモ帳・ブラウザ・ゲームなどへ読み込まれ、ホスト側の AppContainer 制限を受けます。DLL 内で非同期ランタイムを起動しないでください。AppContainer から接続させるためにパイプの ACL を緩和することも禁止です。接続できない場合はキー入力をそのままホストへ返してください。
