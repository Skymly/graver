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

使用 Rust 1.98.1（兩個 MSVC 目標）、.NET 10 與 Python 3.12。完整檢查順序見 [AGENTS.md](AGENTS.md)。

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

可選全拼、五套雙拼鍵位或自訂方案。設定包含每頁 3 至 9 項、橫排或直排、11 組模糊音、`gn` 修正、翻頁鍵、標點配對、全形字元及繁體輸出。離線測試包含 `xiaoCase`、網址和長句。全拼下輸入 `v(12+3)*4/2` 可得到 `30`。`v1` 至 `v9` 顯示符號組，移動選取位置或翻頁後可用數字選取。

`%LOCALAPPDATA%\Graver` 儲存本機明文。短語使用 `編碼=位置,文字`，分類詞庫以 Tab 分隔全拼、詞語和選填的頻次。可調整置頂順序或刪除單筆學習紀錄。學習預設關閉。JSON 移轉套件會取代設定、短語、置頂和自訂雙拼，**匯入後關閉學習**，不含詞頻、分類詞庫或登入啟動項目。請妥善保管私人短語，詳見[資料格式與限制](docs/architecture/overview.md)。

## 開發套件

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
.\tools\verify-package.ps1 -Archive .\target\Graver-dev-YYYYMMDD-HHMMSS.zip
```

以實際 ZIP 檔名取代範例，保留同名暫存目錄。驗證程序會檢查 CRC、檔案內容、DLL 架構與 COM 匯出、[詞庫聲明](crates/graver-engine/data/NOTICE.txt)，再測試解壓後的服務，不註冊 DLL。套件未簽署，登入啟動、[安裝與移除](tools/package-readme.md)、實體鍵盤及滑鼠僅限在可還原的獨立 VM 中驗收，見[功能矩陣](docs/product/feature-parity.md)。

## 禁止事項

請勿將組字引擎、Serde 或 Avalonia 連結進 `graver-tsf`。該 DLL 會被載入記事本、瀏覽器與遊戲等行程，並需承受宿主的 AppContainer 限制。請勿在 DLL 內啟動 async runtime，也勿為了讓 AppContainer 連上管道而放寬 ACL；無法連線時直接將按鍵交還宿主。
