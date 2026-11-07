BIN := target/release/kindred-rs
CORPUS ?= /home/alvaro/kindling-data/ao3_metadata.db
WEB ?= web/dist
PORT ?= 8030

.PHONY: all build test parity web gate preflight deploy

all: build test parity

build:
	cargo build --release --offline

test:
	cargo test

web:
	cd web && pnpm install --reporter=silent && pnpm build

parity: test
	cd web && node scripts/parity.mjs

preflight: build
	$(BIN) --preflight --corpus $(CORPUS) --web-dir $(WEB)

gate:
	scripts/gate.sh http://127.0.0.1:8031

deploy: web
	scripts/deploy.sh
