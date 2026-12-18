PROSECOP := target/release/prosecop

.PHONY: build test lint lint-rust lint-self fmt

build:
	cargo build --release

test:
	cargo test

lint: lint-rust lint-self
lint-rust:
	cargo fmt --check
	cargo clippy --workspace --all-targets -- -D warnings
lint-self: build
	$(PROSECOP) claude@5 --exclude 'src/rules/*/docs.txt,src/rules/*/strings.txt,src/rules/*/identifiers.txt'
	$(PROSECOP) rust
	$(PROSECOP) python

fmt:
	cargo fmt
