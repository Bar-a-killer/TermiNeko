# neko 建置與執行指令。執行 make 顯示指令列表。
# 全部以 Rust 實作：營養模型與存檔（neko-core）、終端機貓（neko）、HTTP API（neko-api）、拜訪服務與桌面程式。

BIN    := target/release/neko
CORE   := target/release/neko-core
PREFIX ?= $(HOME)/.local

.DEFAULT_GOAL := help
.PHONY: help build shell cat claude claude-remove install uninstall api visit-service desktop test fmt check clean

help: ## 列出所有指令
	@echo "make <指令>"
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'

build: $(BIN) ## 編譯 neko、neko-core、neko-api 與 neko-visit-service（僅在原始碼變更時重新編譯）

$(BIN) $(CORE): Cargo.toml Cargo.lock $(shell find src assets -type f)
	cargo build --release

shell: $(BIN) ## 啟動 shell，於終端機空白區域顯示貓（exit 結束）
	@$(BIN) shell

cat: $(BIN) ## 全螢幕模式（q 結束）
	@$(BIN)

claude: $(BIN) ## 將貓外掛安裝到 Claude Code（使用者範圍；直接讀取此 repo 的 mod/）
	claude plugin marketplace add "$(CURDIR)"
	claude plugin install neko@termineko
	@echo "已安裝。已開啟的 Claude Code 執行 /reload-plugins 或重新啟動後生效。"

claude-remove: ## 從 Claude Code 移除貓外掛
	-claude plugin uninstall neko@termineko
	-claude plugin marketplace remove termineko

install: $(BIN) ## 安裝至 ~/.local/bin（以 PREFIX=… 指定其他位置）
	install -Dm755 $(BIN) $(PREFIX)/bin/neko
	install -Dm755 $(CORE) $(PREFIX)/bin/neko-core
	@echo "已安裝：$(PREFIX)/bin/neko、$(PREFIX)/bin/neko-core"

uninstall: ## 移除 make install 安裝的檔案
	rm -f $(PREFIX)/bin/neko $(PREFIX)/bin/neko-core

api: build ## 啟動 HTTP API（http://127.0.0.1:8000/docs）；以 PORT=… 指定埠號
	target/release/neko-api --port $(or $(PORT),8000)

visit-service: build ## 啟動拜訪連線服務（ws://127.0.0.1:8765/visit）
	target/release/neko-visit-service

desktop: ## 編譯 Windows 桌面拜訪程式（target/release/neko-visit）
	cargo build --release --features desktop --bin neko-visit

test: ## 執行全部測試
	cargo test --features desktop

fmt: ## 格式化程式碼
	cargo fmt

check: ## 執行全部檢查：格式、lint、測試、Claude Code 外掛
	cargo fmt --check
	cargo clippy --release --features desktop -q -- -D warnings
	cargo test --features desktop -q
	claude plugin validate mod

clean: ## 刪除編譯產物
	cargo clean
