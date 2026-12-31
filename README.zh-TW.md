# Graver

[English](README.md) | [简体中文](README.zh-CN.md) | **繁體中文** | [日本語](README.ja.md)

[![CI](https://github.com/Skymly/graver/actions/workflows/check.yml/badge.svg)](https://github.com/Skymly/graver/actions/workflows/check.yml)

開發中的 Windows 離線拼音輸入法。TSF 進入點與組字引擎使用 Rust，設定介面使用 F# 與 Avalonia。

**尚不適合日常使用。** 從 COM 按鍵介面到候選字與編輯的原生 RichEdit 測試已通過；僅在執行緒註冊時，系統按鍵管理員仍拒絕第一個按鍵。系統註冊及記事本實體鍵盤輸入尚未驗收。見[驗收證據與限制](docs/testing/acceptance.md)。

## 目錄配置

| 路徑 | 角色 |
| --- | --- |
| `crates/graver-engine` | 組字工作階段，不依賴 Windows |
| `crates/graver-ipc` | 長度前綴訊框與 JSON 通訊協定 |
| `crates/graver-service` | 使用者工作階段內的常駐行程，非 Windows 服務 |
| `crates/graver-tsf` | 供宿主載入的 TSF DLL，目前尚未註冊 |
| `Graver.UI` | 設定視窗 |

文字服務的 CLSID 固定於 `crates/graver-tsf`。完成註冊前請勿修改。每位使用者的管道名稱為 `\\.\pipe\Graver.<SID>`，測試執行個體附加 `.Test.<id>`。

## 建置

需要 Rust 1.98 與 .NET 10。

```powershell
cargo test --workspace
dotnet build Graver.slnx
```

## 試執行

分別在兩個一般權限的終端機中執行，設定視窗會自動讀取。此操作不會安裝鍵盤。

```powershell
cargo run -p graver-service
dotnet run --project Graver.UI
```

每個管道連線有獨立的組字工作階段。TSF 選用 `start_pinyin`，舊用戶端保留 `latin-buffer`。按住 Ctrl 或 Alt 的按鍵會交還宿主處理。管道僅授權給目前使用者，並拒絕遠端用戶端。

可設定每頁 3–9 項、橫排或直排、平翹舌模糊音、`gn` 糾錯及預設關閉的詞頻學習。自訂短語格式為 `編碼=位置,文字`。設定、短語、各自的備份及選用的詞頻以明文存放於 `%LOCALAPPDATA%\Graver`。還原預設設定不會刪除短語或詞頻。

## 開發套件

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
```

在 x64 Windows 上產生未簽署的 `target\Graver-dev-*.zip`，含執行階段、設定、服務、x64/x86 DLL 及[詞庫聲明](crates/graver-engine/data/NOTICE.txt)。解壓後開啟 `app\Graver.UI.exe` → 本机服务 → 启动并连接。登入啟動需自行開啟。另在測試機按[開發套件說明](tools/package-readme.md)以系統管理員權限註冊或取消註冊。尚無簽署的安裝程式或原地升級，也未完全對齊 QQ 拼音，見[功能矩陣](docs/product/feature-parity.md)。

## 禁止事項

請勿將組字引擎、Serde 或 Avalonia 連結進 `graver-tsf`。該 DLL 會被載入記事本、瀏覽器與遊戲等行程，並需承受宿主的 AppContainer 限制。請勿在 DLL 內啟動 async runtime，也勿為了讓 AppContainer 連上管道而放寬 ACL；無法連線時直接將按鍵交還宿主。
