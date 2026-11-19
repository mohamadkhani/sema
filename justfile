# Task runner for codec.

# List available recipes.
default:
    @just --list

# Install the working tree as `codec` in ~/.cargo/bin (overwrites a previous install).
dev-install:
    cargo install --path . --locked --force
    ./scripts/install-skill.sh
    @printf '\ninstalled: %s\n' "$(command -v codec)"

# Install the codec agent skill for OpenCode, Kilo Code, and Claude Code.
install-skill:
    ./scripts/install-skill.sh

# Build the debug binary.
build:
    cargo build

# Build the optimized binary.
release:
    cargo build --release

# Run the test suite.
test:
    cargo test

# Check formatting and lints. This is what CI should run.
lint:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings

# Format the source in place.
fmt:
    cargo fmt

# Print a declaration skeleton: just outline fixtures/Foo.java
outline path:
    cargo run --quiet -- outline {{path}} --pretty

# Print one declaration: just show fixtures/Foo.java::Foo.total
show target:
    cargo run --quiet -- show {{target}} --pretty

# Remove build artifacts.
clean:
    cargo clean
