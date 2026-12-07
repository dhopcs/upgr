# Run `just` to see every recipe.

set positional-arguments

msrv := "1.95"

_default:
    @just --list --unsorted

# Build a debug binary
build:
    cargo build

# Build an optimised binary (slow: LTO and one codegen unit)
release:
    cargo build --release

# Run upgr with your real package managers; pass -n to keep it from changing anything
run *args:
    cargo run -- "$@"

# Run the CLI-only build (no gui or background features)
run-cli *args:
    cargo run --no-default-features -- "$@"

# Run upgr against the fake package managers in demo/
demo *args:
    cargo build
    UPGR_BIN="$PWD/target/debug/upgr" bash -c '. demo/env.sh && upgr "$@"' upgr "$@"

# Install the current tree to ~/.cargo/bin
install:
    cargo install --path . --locked

# Run the tests with every feature; args go to cargo test, e.g. `just test parse`
test *args:
    cargo test --all-features "$@"

# Run the tests without the gui and background features
test-cli *args:
    cargo test --no-default-features "$@"

# Format the code
fmt:
    cargo fmt --all

# Clippy on both feature sets, warnings as errors
lint:
    cargo clippy --all-targets --all-features -- -D warnings
    cargo clippy --all-targets --no-default-features -- -D warnings

# Clippy for Windows, to catch code that only breaks there
lint-windows:
    rustup target add x86_64-pc-windows-gnu
    cargo clippy --target x86_64-pc-windows-gnu --all-targets --all-features -- -D warnings

# Build the API docs; add --open to view them
doc *args:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features "$@"

# Licenses, advisories and banned crates (needs cargo-deny)
deny:
    cargo deny check

# Check that it still builds on the oldest supported Rust
msrv:
    rustup toolchain install {{msrv}} --profile minimal
    cargo +{{msrv}} check --all-features --all-targets

# Everything CI checks. Run this before you push
ci:
    cargo fmt --all --check
    just lint
    just lint-windows
    just test
    just test-cli
    just doc
    just deny
    just msrv

# Record the terminal clips in demo/out/terminal (needs vhs, ttyd and ffmpeg)
record-terminal *tapes:
    demo/render-terminal.sh "$@"

# Record the GUI clips in demo/out/gui (needs ffmpeg)
record-gui *scenes:
    demo/render-gui.sh "$@"
