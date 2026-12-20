# TermiNeko 🐈

在 Windows 桌面或終端機養一隻像素貓。牠會隨時間變餓，吃過什麼、體重和心情都存在自己的電腦上。你可以帶牠去朋友的 Windows 桌面玩，也可以讓牠在終端機的空白處陪你工作。

**[下載 Windows 正式版（TermiNeko.exe）](https://github.com/Bar-a-killer/TermiNeko/releases/latest/download/TermiNeko.exe)** · [查看版本紀錄](https://github.com/Bar-a-killer/TermiNeko/releases)

[邀朋友來玩](#在-windows-養貓與拜訪) · [終端機養貓](#在終端機養貓) · [Claude Code 與 Codex](#在-claude-code-或-codex-裡照顧貓) · [存檔與養成](#存檔與養成) · [CLI 與 API](#用指令或-api-操作) · [參與開發](#參與開發)

## 在 Windows 養貓與拜訪

下載後直接開啟 `TermiNeko.exe`。在「我的貓」按「餵我的貓」、「摸我的貓」或「陪貓玩球」。點「更多動作」可叫貓、跳躍、哄睡、喚醒，也能讓牠抬頭看你、洗臉或打瞌睡。貓咪和球會出現在桌面上，控制視窗下方可以看到名字、體重、飽食度和目前動作。日常養貓可以離線使用。

在「我的貓」按「自訂外觀」，從橘虎斑、黑貓白襪、銀灰斑點、黑白乳牛或暹羅重點色開始。點色塊可改主要毛色和花紋色，也能獨立切換花紋。用滑桿調整白胸、前後腳白襪與白尾尖，最左端可關閉該處白毛。預覽滿意後按「套用外觀」。

從「設定 → 桌面貓咪大小」拖曳滑桿，可在 50% 到 500% 之間調整，預設為 100%。滑桿取得焦點後，可用方向鍵每次微調 1%。大小會立即套用到自己桌面上的貓咪與飯碗，下次開啟時也會保留。

「設定 → 貓咪繪製解析度」可獨立選擇 96 × 64（較省運算）或 192 × 128（輪廓較細緻）。兩種畫質都支援完整縮放範圍。

### 讓我的貓去朋友家

1. **兩人都先開啟一次桌面版。** 第一次啟動會在 Windows 註冊邀請連結的開啟方式。
2. **貓主人**在「拜訪」按「邀請朋友」。看到「邀請已複製」後，把連結貼到聊天訊息傳給朋友。邀請有效期為 10 分鐘。
3. **接待的朋友**點開連結。也可以到「拜訪 → 接受朋友的邀請」直接貼上。雙方確認後，朋友的桌面會出現來訪的貓，主人則會在小視窗看到牠周圍的畫面。

接待時，預設分享的是主要螢幕的桌布與貓；如果程式讀不到桌布，可按「選擇桌布」指定圖片。只有接待者另外按「開放應用程式畫面」並確認，對方才會看到貓附近的實際視窗，分享期間可隨時停止。

### 遇到連線問題

| 遇到的情況 | 可以怎麼做 |
|---|---|
| 點邀請後沒有開啟程式 | 開啟桌面版，按「接受朋友的邀請」貼上完整連結。 |
| 邀請已過期或已使用 | 請貓主人重新按「邀請朋友」，傳送新的連結。 |
| 顯示「無法連上拜訪服務」 | 先確認雙方能上網，再查看[拜訪服務健康檢查](https://visit.barbler.pw/health)。正常時會顯示 `{"status":"ok"}`。若仍失敗，雙方可先開「設定 → 開發者模式」，再重試並查看「開發者」分頁的錯誤原因。 |

正式版支援**雙人拜訪**。兩台電腦透過內建服務配對，之後嘗試直接互傳加密資料；無法直連時由服務中繼。一般使用沿用預設設定即可。「開發者」分頁可查看本次走直連或中繼、調整服務網址與選用的 STUN 位址。關閉開發者模式後仍會沿用已儲存的設定；診斷紀錄只在開啟期間保留於記憶體，最多 200 行。

## 在終端機養貓

在有 Python 3.10 以上、`make` 與 Unix shell 的環境執行以下指令。首次啟動會建立專案虛擬環境並安裝依賴；有 `uv` 時會優先使用它。

```sh
git clone https://github.com/Bar-a-killer/TermiNeko.git
cd TermiNeko
make shell
```

照常輸入指令即可。畫面有新輸出時貓會讓位，開啟 vim、less 等全螢幕程式時會暫時躲起來。底列顯示狀態與快捷鍵。輸入 `exit` 可回到原本的 shell。

| 想做的事 | 操作 |
|---|---|
| 餵食 | 先按 `Ctrl+]`，再按 `1` 乾糧、`2` 濕食或 `3` 零食。連按兩次 `Ctrl+]` 會把按鍵送給 shell。 |
| 在全螢幕改毛色 | 按 `f`，輸入六位色碼（例如 `#6699CC`），按 `Enter` 套用。按 `Esc` 可取消。輸入 `reset` 可還原原本毛色，預設是橘色；若曾在桌面版自訂外觀，就會恢復該外觀的毛色。 |
| 用指令改毛色 | 執行 `neko color '#6699CC'` 把毛色改成藍色，全螢幕、shell 和 tmux 裡的貓會跟著換色。可換成任意六位十六進位色碼。`neko color` 查看目前設定，`neko color reset` 還原原本毛色。若尚未執行 `make install`，請在專案目錄用 `.venv/bin/neko` 代替 `neko`。 |
| 讓貓重生 | 先按 `Ctrl+]`，再按 `R`。Windows 桌面版則從「設定 → 讓貓咪重生」操作。 |
| 看全螢幕動畫與貓咪狀態 | 在專案目錄執行 `make cat`。按 `s` 查看飢餓度、飽食度、體重與心情，再按一次回到動畫。兩個畫面都可按 `q` 離開。 |
| 在其他目錄叫出貓 | 執行 `make install`，確認 `~/.local/bin` 在 `PATH` 中，即可使用 `neko shell`、`neko feed wet` 或 `neko line`。保留專案的 `.venv`。 |

tmux 狀態列可以用 `set -g status-right '#(neko line)'` 顯示一行貓咪狀態。第一次畫動畫時，Numba 會編譯並快取繪圖運算，啟動可能稍久。

如果貓在等指令時睡著了，指令結束就會醒來。在 `neko shell` 裡，普通指令執行超過 10 秒會觸發打盹；在 Claude Code 裡，一輪工作超過 45 秒或 shell 指令超過 10 秒也會觸發。兩個介面透過 `pane.json` 共用動作。

## 在 Claude Code 或 Codex 裡照顧貓

### Claude Code

在專案根目錄執行以下指令，讓貓出現在輸入框上方。

```sh
make build
claude --plugin-dir "$PWD/mod"
```

輸入 `/neko 濕食` 會餵食並寫入紀錄。`/neko 摸摸`、`/neko 丟球`、`/neko 哄睡` 會播放動作；`/neko 收起` 和 `/neko 出來` 控制顯示，`/neko 大小 1.5` 調整解析度。外掛預設使用專案內的 `.venv/bin/neko`，可用 `NEKO_BIN` 指定其他執行檔。

### Codex

在專案根目錄安裝外掛，再從同一個 shell 開啟新的 Codex 對話。

```sh
make build
export NEKO_CORE="$PWD/.venv/bin/neko-core"
codex plugin marketplace add ./codex
codex plugin add neko@neko-local
```

試著說「貓貓呢」、「餵 neko 20 克濕食」或「陪 neko 玩球」。要從其他專案照顧同一隻貓，可在 shell 設定檔將 `NEKO_CORE` 設成該執行檔的絕對路徑。想在對話期間持續看到動畫，可在已安裝 tmux 的環境執行 `make codex`；要接回上一段對話，執行 `sh codex/neko/bin/neko-codex run resume --last`。

## 存檔與養成

同一位使用者在同一台電腦上，桌面版、終端機、外掛和本機 API 預設都讀寫 `~/neko/state.json`。備份養成進度時請複製這個檔案；要另養一隻測試貓，可在啟動前用 `NEKO_STATE` 指定另一個存檔路徑。同目錄的 `pane.json` 保存共用動畫狀態。拜訪朋友時，雙方各自保有自己的貓和存檔。

新貓預設叫 **TCSG12**。飽食度降到 0% 並連續維持 24 小時，貓咪就會餓死。關閉程式的時間也會計入。期間只要吃東西讓飽食度回升，下次歸零時就重新計時。餵食讓飽食度達到 150% 時，貓咪也會因為吃太撐而死亡。

體重會隨飽食度和經過的時間變化。高於 100% 時，每消耗 1 kcal 就會把 1.1 kcal 的過剩熱量存成體重。飽食度在 30% 到 100% 之間時體重維持穩定，低於 30% 時就會逐漸變瘦。

死亡後貓咪會從畫面消失，直到你在「我的貓」按「讓貓咪重生」，或在終端機 shell 按 `Ctrl+]` 再按 `R`，才會回來。重生會保留名字與照顧紀錄，將年齡、體重、飽食度和心情恢復為初始值。重新領養則會以新貓取代目前的存檔。

每次重生都會隨機抽出 0 到 100 的整數作為**飢餓消耗度**。數值越高，貓咪越快餓。0 點的熱量消耗速度是原本的 0.5 倍，50 點是原速，100 點是 1.5 倍，中間按比例變化。新領養的貓和舊存檔預設為 50 點。重生後的數值會存檔，可在全螢幕按 `s` 查看。

重生時還會獨立抽出 1 到 100 的整數作為**食慾**。食慾越高，同一份食物增加的飽食度越少。50 點時是原本的效果，每多 1 點就少原本效果的 1%。例如 100 點時要吃兩份才抵得上原本的一份。新領養的貓和舊存檔預設為 50 點，可在全螢幕按 `s` 查看目前的食慾。

| 遊戲內食物 | 指令代號 | 預設份量 | 熱量 |
|---|---|---:|---:|
| 乾糧 | `dry` | 10 g | 3,800 kcal/kg |
| 濕食 | `wet` | 40 g | 1,000 kcal/kg |
| 零食 | `treat` | 4 g | 3,750 kcal/kg |

遊戲以 4 kg 為理想體重，基準每日熱量為 `70 × 體重(kg)^0.75 × 1.2`，乘上飢餓消耗度對應的倍率就是這隻貓的每日熱量需求。摸摸和玩球會增加心情，餓到肚子空時要先餵才肯玩球。想看體重變化、體態分數與心情的完整規則，可參考[養成模型](neko_api/model.py)。

## 用指令或 API 操作

在專案根目錄執行 `make build` 後，可直接使用核心指令。一般指令回傳 JSON，`line` 回傳適合狀態列的純文字。

```sh
.venv/bin/neko-core status
.venv/bin/neko-core rename 小黑
.venv/bin/neko-core feed wet 30
.venv/bin/neko-core pet
.venv/bin/neko-core play
.venv/bin/neko-core log 5
```

需要從其他程式操作時，執行 `make api` 啟動本機養成 API，再開啟 `http://127.0.0.1:8000/docs` 查看互動文件。預設只監聽本機，沒有身分驗證。需要換埠時可執行 `PORT=9000 make api`。

| 用途 | 端點 |
|---|---|
| 看狀態、查紀錄 | `GET /cat`、`GET /cat/log?limit=20` |
| 照顧與改名 | `POST /cat/feed`、`/cat/pet`、`/cat/play`、`/cat/rename` |
| 查食物或模擬餵法 | `GET /foods`、`GET /nutrition?weight=4.5`、`POST /simulate`。模擬結果獨立於目前存檔。 |
| 測試用存檔操作 | `POST /cat/advance` 快轉時間；`POST /cat/adopt` 重新領養，需傳入 `"confirm": true`。 |

例如，在另一個終端機執行下面的請求，會餵目前的貓 30 g 濕食。Python 程式也可以直接使用 `Store().edit()` 讀寫，或用 `simulate()` 比較不同餵法。[存檔介面](neko_api/store.py) · [模型與模擬](neko_api/model.py)

```sh
curl -s -X POST http://127.0.0.1:8000/cat/feed \
  -H 'Content-Type: application/json' -d '{"food":"wet","grams":30}'
```

## 參與開發

| 要改的地方 | 從這裡開始 |
|---|---|
| 貓的數值、紀錄、CLI 與 HTTP API | [neko_api](neko_api/) |
| 終端機動畫、shell 或外掛 | [neko_terminal](neko_terminal/) · [Claude Code 外掛](mod/) · [Codex 外掛](codex/) |
| Windows 桌面與雙人拜訪 | [桌面介面](neko_visit/desktop.py) · [連線客戶端](neko_visit/client.py) · [配對與中繼服務](neko_visit/service.py) |
| 多人房與房主接手 | **本機原型**。已用三個客戶端驗證主動交棒及房主失聯接任。下一項驗收是透過邀請跨機加入；跨網 Windows 實測待完成。[多人拜訪規格與測試方式](docs/multiplayer-visits.md) |
| 打包與部署 | [Windows 建置腳本](packaging/build_windows.ps1) · [Windows 工作流程](.github/workflows/windows-visit.yml) · [拜訪服務部署手冊](deploy/visit/README.md) |

桌面動畫的目標是 30 FPS，雙人拜訪預覽是 15 FPS。開發顯示效能時，litai3 的 fork 會將 `feat/windows-fps-release` 分支打包到[獨立的 Windows 預覽版](https://github.com/litai3/TermiNeko/releases/tag/windows-preview)。

### 本機測試與建置

在專案根目錄用 `make` 列出指令。`make test` 執行 pytest，`make fmt` 整理格式，`make check` 執行格式檢查、lint、型別檢查、測試和 Claude 外掛驗證（需要 `claude` 指令）。`make visit-service` 啟動本機雙人拜訪服務，預設位於 `ws://127.0.0.1:8765/visit`。排查終端機動畫讓位的原因時，可用 `NEKO_LOG` 指定紀錄檔。

在 Windows 專案目錄用 PowerShell 自行打包時，可將正式拜訪服務位址放進執行檔。建置結果在 `dist/TermiNeko.exe`。

```powershell
$env:NEKO_VISIT_SERVICE = 'wss://visit.barbler.pw/visit'
.\packaging\build_windows.ps1
```

### 協作與發版

1. 從最新的預設分支 `port/python-terminal` 開短期分支，例如 `feat/visit-invitation` 或 `fix/visit-retry`。每完成一個可獨立驗證的步驟就測試並提交一次，commit 標題沿用 `feat:`、`fix:`、`docs:` 等慣例。
2. PR 指向 `port/python-terminal`，寫清楚使用者看到的改變、驗收方式、已測環境與待驗項目。執行 `make check`，並依分支保護規則完成 CI 與審查。
3. 桌面功能在合併前先驗收候選版。從該 PR 的 Windows Actions 下載 `TermiNeko-Windows` artifact，解壓後執行。涉及雙人拜訪時，兩位測試者各用一台 Windows 電腦和全新設定，在一般模式完成邀請、接待、確認兩端畫面與結束拜訪。把結果和候選 commit 記在 PR。
4. 合併後，符合 Windows 工作流程路徑條件的變更會自動發布正式版。也可在預設分支手動執行工作流程，或用 `windows-desktop-*` 標籤發行已驗收並合併的提交。發布後從 Release 下載執行檔、核對來源 commit，再提供下載連結。GitHub Actions 變數 `NEKO_VISIT_SERVICE` 可覆寫打包時的服務位址。
5. 拜訪後端使用獨立的 `deploy/visit-service` 部署分支。先透過 PR 把服務變更合併到預設分支，再將部署分支推進到選定的 commit。確認主機已更新、公開健康檢查正常，並用兩個客戶端完成一次拜訪。[部署與檢查指令](deploy/visit/README.md)

## 授權

[MIT License](LICENSE)
