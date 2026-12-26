# neko 🐈 — 住在終端機裡的貓

一隻用真實營養學規則養的貓。時間是真的在走：你不餵牠，牠會餓、會瘦；餵太多，牠會胖。
牠住在你的終端機空白處，也會在 Claude Code 的輸入框上方陪 Claude 工作。

全部以 Rust 寫成，一個 crate 產生以下執行檔：

| 執行檔 | 做什麼 |
|---|---|
| `neko-core` | **所有計算和紀錄**：營養模型、心情、體重、紀錄、存檔（`state.json`） |
| `neko` | 像素貓動畫、`neko shell`、Claude Code／Codex 外掛用的畫面 |
| `neko-api` | HTTP API 與體重模擬 |
| `neko-visit-service` | 雙人拜訪的連線服務（WebSocket 訊號與加密中繼） |
| `neko-visit` | Windows 桌面拜訪程式（`--features desktop`） |

`mod/` 是 Claude Code 外掛（TypeScript），`codex/` 是 Codex 外掛。終端機、Claude Code、HTTP API 都讀寫同一份存檔，所有寫入都經過同一個檔案鎖，看到的永遠是同一隻貓。

---

## 快速開始

需要 [Rust](https://rustup.rs/)。

```bash
make            # 列出所有指令
make shell      # 開一個 shell，貓住在終端機的空白處（第一次會自動編譯）
make install    # 裝到 ~/.local/bin，之後在哪裡都能直接打 neko shell
```

新領養的貓預設叫 **TCSG12**，改名：`target/release/neko-core rename 小黑`。

---

## 用法

### neko shell：貓住在終端機的空白處

```bash
neko shell        # 或 make shell；exit 離開
```

- 終端機照常使用。貓只出現在現在空白、而且平常很少被寫到的地方（多半是右下角）。
- 輸出一碰到貓那塊，那塊立刻還給你；不急的時候（例如游標靠近）貓會走過去、跳過去換位置。
- vim、less 這類全螢幕程式執行時貓先躲起來。
- 最下面一列是貓的狀態：`(^.^) TCSG12 3.99kg 肚子47%`。
- 餵食：先按 **Ctrl+]**，再按 **1** 乾糧、**2** 濕食、**3** 零食；**R** 讓過世的貓重生。也可以執行 `neko feed dry|wet|treat`。

### Claude Code 外掛

`mod/` 讓貓在 Claude 工作時陪在輸入框上方：看你打字、陪 Claude 改檔、指令失敗嚇一跳、做完叫你。

執行 `make claude`：編譯後將外掛安裝到 Claude Code（使用者範圍）。外掛直接讀取此 repo 的 `mod/`，修改後執行 `/reload-plugins` 即生效，因此安裝後不要移動 repo。移除：`make claude-remove`。

外掛會執行 `<repo>/target/release/neko`；放在別的地方的話設定 `NEKO_BIN`。

| 指令 | 做什麼 |
|---|---|
| `/neko 乾糧`、`/neko 濕食`、`/neko 零食` | 餵食（英文 `dry`、`wet`、`treat` 也可以） |
| `/neko 摸摸`、`丟球`、`叫牠`、`跳`、`哄睡`、`吃飯` | 讓貓做動作（只有動畫，不影響營養） |
| `/neko 收起`、`/neko 出來` | 把貓藏起來 / 叫出來 |
| `/neko 大小 1.5` | 調整解析度（字調小之後可以調大，貓畫得更細） |

### 其他

```bash
neko              # 全螢幕的貓（按 q 離開）
neko feed wet     # 餵食（dry 乾糧 10 克、wet 濕食 40 克、treat 零食 4 克）
```

### 行為

行為分為主要行為與過渡行為。過渡行為由程式依目前姿勢、面向、位置自動補上。

| 類別 | 行為 |
|---|---|
| 主要行為（閒晃） | 坐著發呆、轉過來看你、洗臉、打呵欠、趴著休息、聞地板（走到新地方後） |
| 主要行為（動作） | 吃飯、被摸、追球、抬頭聽、邊看邊洗臉、回應叫聲、跳、小睡、等到睡著、醒來叫你 |
| 過渡行為 | 站起、坐下、趴下、蹲低、原地轉身、迴轉、走路、跑、休息後起身伸懶腰 |

- 走路後貓會留在新位置，之後的行為從那裡開始；動作做完也留在原地。
- 每整點的最後一段會走回畫面中間。

### 貓什麼時候會睡覺

貓不會自己睡，只有在「等」的時候才會：

| 什麼時候 | 哪裡 | 什麼時候醒 |
|---|---|---|
| Claude 這一輪做了超過 45 秒 | Claude Code | 這一輪結束 |
| Claude 跑的 shell 指令超過 10 秒還沒好 | Claude Code | 指令跑完 |
| 你在 `neko shell` 跑的指令超過 10 秒還沒好（vim、less 不算） | neko shell | 指令跑完 |
| `/neko 哄睡` | Claude Code | 睡 20 秒左右 |

動畫狀態存在 `pane.json`，neko shell 和 Claude Code 共用，所以兩邊的貓會一起睡、一起醒。

---

## 規則（營養模型）

| 項目 | 公式 / 數值 |
|---|---|
| 每日熱量需求 | `70 × 體重(kg)^0.75 × 1.2`（RER × 結紮成貓係數） |
| 體重變化 | 每多吃或少吃 7000 kcal，體重 ±1 kg |
| 肚子容量 | 最多存一天份，吃超過的直接變成體重 |
| 理想體重 | 4.0 kg；體重下限 2.88 kg（太久沒回來會有鄰居幫忙餵） |
| 體態分數 BCS | 1–9，5 為理想，每偏離理想體重 10% 差一級 |
| 心情 | 每小時 −1.5；摸摸 +3、玩球 +18、零食 +10、吃飽 +6、吃太撐 −5 |

| 食物 | kcal/kg | 預設份量 |
|---|---|---|
| 乾糧 `dry` | 3800 | 10 g |
| 濕食 `wet` | 1000 | 40 g |
| 零食 `treat` | 3750 | 4 g |

`mood` 可能是：`starving`、`hungry`、`full`、`bored`、`happy`、`ok`。

---

## 核心

### neko-core

終端機版和外掛都透過這個指令讀寫存檔，你也可以自己用：

```bash
neko-core status          # 狀態（JSON）
neko-core line            # (^.^) TCSG12 3.99kg 肚子17%
neko-core feed wet 30     # 餵 30 克濕食
neko-core pet | play      # 摸摸、丟球
neko-core rename 小黑     # 改名（最多 12 字）
neko-core log 5           # 最近 5 筆紀錄
neko-core adopt [名字]    # 重新領養（目前這隻會離開）
```

成功時印 `{"ok": true, "message": ..., "cat": {...}}`，失敗時印 `{"ok": false, "error": ...}` 並以 1 結束。

### HTTP API

```bash
make api                        # http://127.0.0.1:8000，文件在 /docs（Swagger UI）
PORT=9000 make api
```

| 方法 | 路徑 | 說明 |
|---|---|---|
| `GET` | `/cat` | 貓現在的狀態 |
| `GET` | `/cat/log?limit=20` | 最近的紀錄 |
| `POST` | `/cat/feed` | 餵食 `{"food": "dry" \| "wet" \| "treat", "grams": 30}`（grams 可省略） |
| `POST` | `/cat/pet` | 摸摸 |
| `POST` | `/cat/play` | 丟球；貓餓壞了會回 `409` |
| `POST` | `/cat/rename` | 改名 `{"name": "小黑"}`（最多 12 字） |
| `POST` | `/cat/advance` | 快轉時間 `{"hours": 6}`（測試用） |
| `POST` | `/cat/adopt` | 重新領養 `{"name": "新貓", "confirm": true}` |
| `GET` | `/foods` | 食物種類與熱量 |
| `GET` | `/nutrition?weight=4.5` | 某個體重一天該吃多少（kcal、乾糧克數、濕食克數） |
| `POST` | `/simulate` | 模擬固定餵法下的體重變化，**不影響存檔** |

```bash
$ curl -s -X POST localhost:8000/cat/feed -H 'Content-Type: application/json' -d '{"food": "wet"}'
{"message":"TCSG12 吃了 40 克（40 kcal）","cat":{"name":"TCSG12","weight_kg":3.986,"bcs":5,"mood":"ok","face":"o.o", ...}}

$ curl -s -X POST localhost:8000/simulate -H 'Content-Type: application/json' \
       -d '{"start_weight": 4, "daily_kcal": 280, "days": 90, "jitter": 0.1, "seed": 1}'
[{"day":0,"w":4.0,"bcs":5,"need":237.6}, ..., {"day":90,"w":4.3974,"bcs":6,"need":255.1}]
```

API 預設只聽 `127.0.0.1`，而且沒有驗證；要對外開放的話請自己加上驗證。

### 拜訪

```bash
make visit-service              # ws://127.0.0.1:8765/visit，健康檢查 /health
make desktop                    # 編譯 Windows 桌面拜訪程式
```

桌面程式讓貓住在 Windows 桌面最下方，也能帶貓去朋友的桌面拜訪。部署方式見 [deploy/visit](deploy/visit/README.md)，多人版設計見 [docs/multiplayer-visits.md](docs/multiplayer-visits.md)。

---

## 開發

```bash
make test       # cargo test（含桌面程式）
make fmt        # 整理格式（rustfmt）
make check      # 全部檢查一次：格式、clippy、測試、外掛驗證
make clean      # 刪掉編譯產物
```

| 環境變數 | 用途 |
|---|---|
| `NEKO_STATE` | 存檔位置（預設 `~/neko/state.json`；`pane.json` 等動畫狀態放在同一個資料夾） |
| `NEKO_CORE` | 外部 `neko-core` 指令（預設使用 `neko` 內建的核心） |
| `NEKO_BIN` | Claude Code 外掛用的 `neko` 執行檔（預設 `<repo>/target/release/neko`） |
| `NEKO_LOG` | neko shell 把貓換位置的原因寫到這個檔案（除錯用） |
| `NEKO_VISIT_SERVICE` | 桌面程式預設的拜訪服務位址（建置時設定會內嵌到執行檔） |
| `NEKO_VISIT_STUN` | 拜訪直連使用的 STUN 伺服器 |
| `NEKO_VISIT_WALLPAPER` | 接待時使用的桌布圖片（預設讀取 Windows 桌布） |

### 專案結構

```
.
├── src/
│   ├── api/             營養模型、存檔（原子寫入 + 檔案鎖）、操作、neko-core、HTTP API
│   ├── term/            像素貓：姿勢、動作劇本、繪製、全螢幕版、neko shell（pty、終端機模擬、讓位）
│   ├── visit/           拜訪：加密、連線服務、用戶端（WebRTC）、房主交接、桌面程式
│   └── bin/             各執行檔的進入點
├── assets/              API 文件（openapi.json）、桌面圖示
├── mod/                 Claude Code 外掛（hooks/register.tsx）
├── codex/               Codex 外掛
├── deploy/visit/        拜訪服務的容器與 systemd 設定
├── packaging/           Windows 打包腳本
├── Makefile
└── Cargo.toml
```

## 授權

[MIT](LICENSE)
