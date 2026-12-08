# neko 🐈 — 住在終端機裡的貓

一隻用真實營養學規則養的貓。時間是真的在走：你不餵牠，牠會餓、會瘦；餵太多，牠會胖。
牠住在你的終端機空白處，也會在 Claude Code 的輸入框上方陪 Claude 工作。

| 部分 | 語言 | 做什麼 |
|---|---|---|
| `neko_api/` | Python | **所有計算和紀錄**：營養模型、心情、體重、紀錄、存檔（`state.json`）、`neko-core` 指令、HTTP API、體重模擬 |
| `neko_terminal/` | Python | **畫面和終端機互動**：像素貓動畫、`neko shell`、Claude Code 外掛用的畫面 |
| `neko_visit/` | Python | **遠端拜訪**：Windows 桌面視窗、邀請、端對端加密與連線服務 |
| `mod/` | TypeScript | Claude Code 外掛：輸入框上方的貓 |
| `codex/` | Codex 外掛 | 在對話裡查狀態、餵貓、玩球，和終端機共用存檔 |

終端機直接使用 `neko_api` 的營養模型和存檔鎖，Claude Code、Codex 和 HTTP API 共用同一隻貓。像素動畫使用 NumPy 和 Numba，第一次繪圖時會編譯數值運算並快取。

---

## 快速開始

需要 Python 3.10 以上（有 [uv](https://github.com/astral-sh/uv) 會自動用它）。

```bash
make            # 列出所有指令
make shell      # 開一個 shell，貓住在終端機的空白處（第一次會自動建立 .venv 並安裝依賴）
make install    # 裝到 ~/.local/bin，之後在哪裡都能直接打 neko shell
```

新領養的貓預設叫 **TCSG12**，改名：`.venv/bin/neko-core rename 小黑`。

---

## Windows 桌面版

在 Windows 上安裝桌面依賴後執行 `neko-visit`，或從 [GitHub Releases](https://github.com/Bar-a-killer/TermiNeko/releases) 下載 `TermiNeko.exe`。也可以在原始碼目錄執行 `./packaging/build_windows.ps1` 建置執行檔。第一次開啟時會替目前使用者註冊 `temineko://` 邀請連結。

開啟後會先看到「我的貓」，可餵食或摸摸貓咪。視窗左下角顯示名字、體重與飽食度，右下角顯示目前動作。「拜訪」分頁提供邀請與接待功能。

桌面動畫目標為 30 FPS，拜訪預覽目標為 15 FPS。

當 `port/python-terminal` 的 Windows 相關變更通過建置與執行檔啟動檢查後，GitHub Actions 會自動建立含有執行檔的 Release。在該分支手動執行 Windows 工作流程也會發行。推送 `windows-desktop-*` 標籤則會建置並發行該標籤指向的版本。

在 litai3 的 fork 中，推送到 `feat/windows-fps-release` 會自動建置。通過檢查後，可從[固定測試版連結](https://github.com/litai3/TermiNeko/releases/download/windows-preview/TermiNeko.exe) 下載最新的 `TermiNeko.exe`。

在「拜訪」按「邀請朋友」，等畫面提示邀請已複製，就能貼到聊天訊息傳給朋友。朋友可以直接點開連結，也可以在程式內按「接受朋友的邀請」貼上。雙方確認後，主人會看到貓咪附近的畫面。

「設定 → 開發者模式」可顯示「開發者」分頁，調整連線服務與選用的 STUN 位址，查看連線事件、傳輸方式與錯誤原因。正式桌面版內建 `wss://visit.barbler.pw/visit`。維護者可用 GitHub Actions 變數 `NEKO_VISIT_SERVICE` 覆寫。服務部署方式見 [部署說明](deploy/visit/README.md)。關閉開發者模式後仍使用已儲存的設定。診斷紀錄僅在開啟期間保留於記憶體，最多 200 行。

接待者預設使用目前的 Windows 桌布，接受前會看到桌布將對對方顯示的提醒；無法讀取系統桌布時需自行選擇圖片。應用程式畫面只會在接待者明確開啟分享時傳送，分享期間可隨時停止。Windows 版目前以主要螢幕為拜訪畫面。

從「設定 → 讓貓咪重生」確認後可恢復初始年齡、體重、飽足度和心情，並保留名字和照顧紀錄。

此桌面版本目前只啟用 Windows；Linux X11 支援會在實際測試後另行加入。

---

## 用法

### neko shell：貓住在終端機的空白處

```bash
neko shell        # 或 make shell；exit 離開
```

- 終端機照常使用。貓只出現在現在空白、而且平常很少被寫到的地方（多半是右下角）。
- 輸出一碰到貓那塊，那塊立刻還給你；不急的時候（例如游標靠近）貓會走過去、跳過去換位置。
- vim、less 這類全螢幕程式執行時貓先躲起來。
- 最下面一列顯示貓的狀態和餵食快捷鍵。
- 重生：按 **Ctrl+]** 再按 **R**，讓貓咪恢復初始狀態並保留名字和照顧紀錄。
- 餵食：按 **Ctrl+]** 再按 **1** 乾糧、**2** 濕食、**3** 零食。餵完會更新貓和底部狀態列，3 秒後在 shell 閒置時清除提示列以外的畫面。這段時間若繼續輸入指令，就會取消清除。連按兩次 Ctrl+] 可送出這個按鍵給 shell。

### Claude Code 外掛

`mod/` 讓貓在 Claude 工作時陪在輸入框上方：看你打字、陪 Claude 改檔、指令失敗嚇一跳、做完叫你。

1. `make build`
2. 把 `mod/` 加進 Claude Code 的外掛資料夾，例如設定 `CLAUDE_CODE_PLUGIN_DIRS=<repo>/mod`

外掛會執行 `<repo>/.venv/bin/neko`；放在別的地方的話設定 `NEKO_BIN`。

| 指令 | 做什麼 |
|---|---|
| `/neko 乾糧`、`/neko 濕食`、`/neko 零食` | 餵食（英文 `dry`、`wet`、`treat` 也可以） |
| `/neko 摸摸`、`丟球`、`叫牠`、`跳`、`哄睡`、`吃飯` | 讓貓做動作（只有動畫，不影響營養） |
| `/neko 收起`、`/neko 出來` | 把貓藏起來 / 叫出來 |
| `/neko 大小 1.5` | 調整解析度（字調小之後可以調大，貓畫得更細） |

### Codex 外掛

在專案根目錄用 Codex CLI 安裝：

```bash
make build venv
export NEKO_CORE="$PWD/.venv/bin/neko-core"
codex plugin marketplace add ./codex
codex plugin add neko@neko-local
```

從同一個 shell 開啟新的 Codex 對話，輸入「看看 neko 餓不餓」、「餵 neko 20 克濕食」或「陪 neko 玩球」。也可以在技能選單選 `neko:cat`。外掛會在對話中回報結果，狀態和終端機一樣存在 `~/neko/state.json`（可用 `NEKO_STATE` 指定）。如果想從其他專案使用，在 shell 設定檔裡把 `NEKO_CORE` 設為上述執行檔的絕對路徑。

輸入「貓貓呢」會在對話裡看到貓目前的像素圖。想在打字和等回覆時都看到動畫，在終端機執行 `make codex`（需要 tmux）。Codex 會開在上方，像素貓住在下方十行；離開 Codex 時，貓的窗格會一起關閉。要接回上一個對話可用 `sh codex/neko/bin/neko-codex run resume --last`。

### 其他

```bash
neko              # 全螢幕的貓（按 q 離開）
neko line         # 一行狀態，給 tmux 狀態列：set -g status-right '#(neko line)'
neko feed wet     # 餵食（dry 乾糧 10 克、wet 濕食 40 克、treat 零食 4 克）
```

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
| 肚子容量 | 最多存一天半的熱量（飽食度 150%），超出容量的熱量轉成體重 |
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

## Python 核心

### neko-core

終端機版靠這個指令跟 Python 講話，你也可以自己用：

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

### 在 Python 裡直接用

```python
from neko_api.model import FOODS, need, simulate
from neko_api.store import Store

print(need(4.0))                      # 237.6 kcal/天

with Store().edit() as cat:           # 讀檔 → 算到現在 → 修改 → 存回
    print(cat.feed(FOODS["dry"], 15))

points = simulate(start_w=4.0, daily_kcal=260, days=180)
```

---

## 開發

多人拜訪的設計提案涵蓋房間目錄、玩家直連、房主負載與跨網驗收方式。詳見[多人拜訪與輕量房間目錄](docs/multiplayer-visits.md)。

### 協作與發版

1. 從最新的預設分支 `port/python-terminal` 開短期分支，例如 `feat/visit-invitation` 或 `fix/visit-retry`。每個 PR 聚焦一個可獨立驗收的改動，commit 標題沿用 `feat:`、`fix:`、`docs:` 等慣例。
2. 將 PR 指向 `port/python-terminal`，說明使用者會看到什麼、如何重現或驗收，以及哪些環境已測過。提交前執行相關測試；完整本機檢查使用 `make check`。依 GitHub 分支保護規則完成審查與 CI，再透過 PR 合併。
3. 桌面功能先驗收 PR 的候選執行檔。到該次 Windows Actions 下載 `TermiNeko-Windows` artifact，解壓並執行 `TermiNeko.exe`。涉及拜訪時，兩人在各自的 Windows 電腦用全新設定開啟一般模式，一人建立並傳送邀請，另一人點開，雙方確認後都能看見貓，再結束拜訪。將實測結果與候選 commit 記在 PR；仍待實測的項目也要寫明。預設分支上的 Windows 相關變更會觸發正式發行，因此這項驗收要在合併前完成。
4. 正式版從已合併的 commit 發行。若用 `windows-desktop-*` 標籤發版，將標籤指向同一個已驗收、已合併的版本。發布後從 Release 下載執行檔並核對來源 commit；交付時附上下載連結，明確區分本機完成、候選版可測與正式版已發布。

拜訪伺服器使用獨立的 `deploy/visit-service` 部署分支。服務變更先透過 PR 合併到預設分支，準備部署時再將部署分支推進至選定的已合併 commit。確認主機裝上該版本、公開健康檢查正常，並用兩個客戶端完成一次拜訪。詳見[拜訪服務部署說明](deploy/visit/README.md)。

### 本機檢查

```bash
make test       # Python 測試
make fmt        # 整理格式（ruff）
make check      # 全部檢查一次：格式、ruff、測試、外掛驗證
make clean      # 刪掉編譯產物和快取
```

| 環境變數 | 用途 |
|---|---|
| `NEKO_STATE` | 存檔位置（預設 `~/neko/state.json`；`pane.json` 等動畫狀態放在同一個資料夾） |
| `NEKO_CORE` | `neko-core` 指令的覆寫路徑。終端機預設直接呼叫 Python 核心 |
| `NEKO_BIN` | Claude Code 外掛用的 `neko` 執行檔（預設 `<repo>/.venv/bin/neko`） |
| `NEKO_LOG` | neko shell 把貓換位置的原因寫到這個檔案（除錯用） |

### 專案結構

```
.
├── neko_api/            Python：所有計算和紀錄
│   ├── model.py         營養模型、心情、吃飯的規則 + 模擬
│   ├── store.py         讀寫 state.json（原子寫入 + 檔案鎖）
│   ├── core.py          每個操作（餵食、摸摸、改名…）和狀態格式
│   ├── cli.py           neko-core 指令
│   └── server.py        FastAPI 路由
├── neko_terminal/       Python 終端機與動畫
│   ├── cli.py           neko 指令、Claude Code 的動畫串流
│   ├── animation.py     動作劇本與共用的 pane.json
│   ├── poses.py         骨架與步態
│   ├── geometry.py      立體模型
│   ├── render.py        光線步進與像素著色
│   ├── scene.py         組合畫面、輸出 Raster 格子
│   ├── terminal.py      全螢幕與 tmux 窗格
│   └── shell.py         neko shell：pty、找空白處、讓位、狀態列
├── mod/                 Claude Code 外掛（hooks/register.tsx）
├── tests/               pytest
├── Makefile
└── pyproject.toml
```

## 授權

[MIT](LICENSE)
