# Photo Manager Desktop

參考 [wayne-1211/photoManager](https://github.com/wayne-1211/photoManager) 製作的桌面版，2.0 起以 Rust（egui / eframe）重寫。舊的 Python（PySide6）版本完整保留在 `backup/`。

直接讀取及整理本機照片，照片不會上傳。支援 JPEG、TIFF、HEIC／HEIF（HEIC 透過 Windows 內建的 WIC 解碼，需要「HEIF 影像延伸模組」）。

## 功能

- **照片**：虛擬捲動的縮圖牆 / 清單，依日期、相機、鏡頭、分類、相似度或連拍分組；EXIF 篩選、顯示欄位自訂、完整 EXIF 檢視。
- **整理**：鍵盤快速鍵標記分類（空白鍵看大圖），預覽整理計畫後一次移動 / 複製到分類資料夾。
- **改名**：樣板（`{date}`、`{model}`、`{n}`…）、起始編號、補零、大小寫、一般 / 正規表示式取代，先預覽再改名。
- **統計**：拍攝時間、相機、鏡頭、焦段、光圈、快門、ISO 等圖表，星期 × 時段熱度圖。
- **編輯工具**：裁切旋轉（含自動找水平）、調整（自動調整、白平衡到顆粒、色調曲線、銳利化、雜訊抑制、15 種攝影風格、聚光燈、主體遮罩）、景深模糊、EXIF 相框、照片色卡。每個工具都能「暫存」（Ctrl+Shift+S，只留在記憶體）或「儲存」（Ctrl+S），切到下一個工具會接著編輯，避免重複壓縮；按住空白鍵看原圖。
- **AI 模型（選用）**：景深模糊可選 Depth Anything V2、主體遮罩可選 U²-Net；可在工具內或設定 → AI 模型下載與刪除（模型與 ONNX Runtime 都放快取資料夾，不算進 exe），沒下載就用快速估計。
- **設定**：分類設定檔（範本、匯入 / 匯出 JSON）、本次操作紀錄、主題與強調色、清除快取。

快捷鍵：Ctrl+O 開啟資料夾、Ctrl+Shift+O 開啟檔案、F5 重新掃描、Ctrl+1…9 換頁、Ctrl+\ 收合側欄。

## 執行與建置

需要 [Rust](https://rustup.rs/)（1.85 以上，edition 2024）。

```powershell
cargo run --release
```

指定資料夾或照片：

```powershell
cargo run --release -- D:\Photos\2026-09
```

建置出的程式在 `target\release\photomanager.exe`；把 `assets\` 資料夾放在 exe 旁邊即可帶走（分類預設值已編進 exe）。

```powershell
cargo test
```

## 資料位置

與 Python 版相同，升級後設定與標記會沿用。

| 內容 | 位置 |
| --- | --- |
| 設定、分類、分類設定檔 | `%APPDATA%\PhotoManager\` |
| 照片標記 | `%APPDATA%\PhotoManager\marks\` |
| 縮圖快取、EXIF 快取（`exif.jsonl`） | `%LOCALAPPDATA%\PhotoManager\` |

快取可隨時刪除（設定 → 外觀與快取 → 清除快取），不影響照片與標記。

## 程式結構

```
src/
  main.rs        視窗與啟動
  paths.rs       資料路徑      store.rs    設定 JSON
  exif.rs        EXIF 解析（JPEG / TIFF / HEIF）
  imaging.rs     解碼（JPEG 縮放解碼、WIC 後援）、存檔
  library.rs     照片清單、背景工作池（大圖 > 縮圖 > 掃描）、快取
  categories.rs  分類與設定檔  filters.rs  篩選與分組
  ops.rs         整理與改名的計畫與執行
  history.rs     操作紀錄
  models.rs      選用 AI 模型：下載、ONNX Runtime 動態載入、推論
  ui/            各頁面；theme.rs 是設計系統，edit/ 是編輯工具
docs/Rust介面設計規範.md   通用的 Rust 桌面 App 介面規範
```

## 與 Python 版的差異

- 單一 exe 約 9 MB（Python 打包版約 170 MB）；不需要 Python。
- **尚未移植**：主體遮罩的智慧筆刷修邊、照片參數示波器、相框的品牌標誌上傳、色卡的貼上圖片、安裝程式與 exe 圖示。
