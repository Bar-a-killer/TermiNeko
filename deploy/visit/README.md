# 拜訪服務部署

桌面版使用 `wss://visit.barbler.pw/visit`。Cloudflare Tunnel 轉送至主機的 `127.0.0.1:8765`，公開健康檢查位於 `https://visit.barbler.pw/health`。

推送到 `deploy/visit-service` 後，GitHub Actions 測試協定、中繼與直連，建置 Linux 容器並檢查容器的健康端點。成功後以 Git commit 為版本發布服務用的 prerelease，Windows 下載頁維持原本的正式版。主機每五分鐘檢查部署分支，只下載符合該 commit 的映像，核對 SHA-256，啟動後再驗證服務。更新失敗時，部署程序會嘗試恢復先前的映像。更新或重啟服務會結束進行中的拜訪。

主機以使用者層級的 systemd 執行 Podman、更新計時器及獨立的 Cloudflare Tunnel。部署腳本安裝在 `~/.local/lib/termineko-visit/update`。專用 Tunnel 設定在 `~/.config/termineko-visit/tunnel.yml`，由主機保管憑證。發行映像由 GitHub Releases 提供，主機下載時不需要 GitHub 寫入權限。

檢查主機狀態：

```sh
systemctl --user status termineko-visit.service termineko-visit-tunnel.service termineko-visit-update.timer
journalctl --user -u termineko-visit-update.service -n 30
curl --fail https://visit.barbler.pw/health
```
