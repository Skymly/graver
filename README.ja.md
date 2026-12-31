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

Rust 1.98 と .NET 10 が必要です。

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

候補数（3～9）、縦横表示、そり舌音のあいまい検索、`gn` 補正、学習（初期状態では無効）を設定できます。定型句は `コード=順位,テキスト` 形式です。設定、定型句、両者のバックアップ、任意の使用回数は `%LOCALAPPDATA%\Graver` に平文で保存されます。設定をリセットしても定型句と使用回数は削除されません。

## 開発用パッケージ

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
```

x64 Windows 用の未署名 `target\Graver-dev-*.zip` にランタイム、設定画面、サービス、x64/x86 DLL、[辞書の権利表記](crates/graver-engine/data/NOTICE.txt) が含まれます。展開後 `app\Graver.UI.exe` → 本机服务 → 启动并连接 を選択します。ログイン時の起動は任意です。登録・解除はテスト機で管理者として[手順書](tools/package-readme.md)に従って実行します。署名済みインストーラー、上書き更新、QQ 拼音の全機能は未提供です。[機能比較](docs/product/feature-parity.md)を参照してください。

## 禁止事項

`graver-tsf` に変換エンジン、Serde、Avalonia をリンクしないでください。この DLL はメモ帳・ブラウザ・ゲームなどへ読み込まれ、ホスト側の AppContainer 制限を受けます。DLL 内で非同期ランタイムを起動しないでください。AppContainer から接続させるためにパイプの ACL を緩和することも禁止です。接続できない場合はキー入力をそのままホストへ返してください。
