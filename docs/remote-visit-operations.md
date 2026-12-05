# 遠端拜訪服務操作說明

第一版用於少量朋友測試。桌面程式與連線服務是不同程序：使用者安裝桌面程式；TemiNeko 專案部署一份常駐連線服務。

## Railway 部署

從包含根目錄 `Dockerfile` 的分支建立 Railway 服務。Railway 會自動用 Dockerfile 建置；清除先前在服務設定中填入的 Build Command、Start Command、`RAILPACK_INSTALL_CMD` 與 `RAILPACK_PYTHON_VERSION`，避免覆寫容器內的安裝與啟動方式。若必須填 Start Command，只填 `python -m neko_visit.service`，不要在 Dockerfile 模式中直接使用 `$PORT`。Healthcheck Path 設為 `/health`，保持單一 replica。產生 Railway 公開網域後，先開啟 `https://<網域>/health` 確認回傳 `{"status":"ok"}`，再於桌面程式的「連線服務」欄填入 `wss://<網域>/visit`。

Dockerfile 在同一個 Python 環境安裝依賴並啟動服務；程式直接讀取 Railway 提供的 `PORT`，不依賴 shell 展開。若未設定 `PORT`，本機容器預設只監聽 `127.0.0.1:8765`。服務的邀請狀態只存在單一程序記憶體，不能以多個 worker 或 replica 執行。

## 啟動服務

在有公網域名的主機安裝 Python 3.10 以上，從專案目錄執行：

```bash
python3 -m venv .venv
.venv/bin/pip install '.[visit-server]'
.venv/bin/neko-visit-service --host 127.0.0.1 --port 8765 --stun stun:visit.example.org:3478
```

在前面放置支援 WebSocket 的 HTTPS 反向代理，例如 Caddy：

```caddyfile
visit.example.org {
    reverse_proxy 127.0.0.1:8765
}
```

桌面程式使用 `wss://visit.example.org/visit`。公開網路必須使用 WSS；不應將既有的 `neko-api` 對外開放。連線服務的 `/health` 可供健康檢查。

## 直連與中繼

連線服務負責邀請、雙方確認、WebRTC 協商，以及直連失敗時即時轉送已加密的貓咪與預覽畫面。`--stun` 會把 STUN 位址提供給雙方程式；STUN 服務需由專案另外提供。未設定時仍會嘗試區域網路直連，跨網路通常使用加密中繼。服務端不接收邀請秘密，不解密或保存桌布、應用程式畫面及活動錄影。

目前邀請與拜訪狀態只存在單一服務程序的記憶體中。請以單一 worker 執行；程序重啟會結束當前拜訪，尚未使用的邀請也會失效。公開擴大前需再評估連線量、頻寬與多程序狀態共用。
