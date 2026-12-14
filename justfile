default:
    @just --list

# Run all checks (mirrors CI)
check:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo nextest run

# Build the debug binary
build:
    cargo build

# Build the optimized binary (target/release/jgl)
release:
    cargo build --release --locked

# Install jgl from this directory into ~/.cargo/bin
install:
    cargo install --path . --locked

# Format code
fmt:
    cargo fmt

# Run clippy, warnings are errors
lint:
    cargo clippy --all-targets -- -D warnings

# Run all tests
test:
    cargo nextest run

# Run integration tests only
integration:
    cargo nextest run --test integration

# Run tests in watch mode
dev:
    bacon test

# Check licenses and security advisories (requires cargo-deny)
deny:
    cargo deny --all-features check

# Delete all build output
clean:
    cargo clean
