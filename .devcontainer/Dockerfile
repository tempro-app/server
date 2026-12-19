# Workspace image of the dev container: Rust (rustup), Node is added by the
# devcontainer feature, plus the tools the justfile uses. The pinned Rust
# toolchain (rust-toolchain.toml) is installed by onCreateCommand.
FROM mcr.microsoft.com/devcontainers/rust:1-bookworm

# psql for `just db-reset` against the sidecar database.
RUN apt-get update \
 && apt-get install -y --no-install-recommends postgresql-client \
 && rm -rf /var/lib/apt/lists/*

USER vscode
RUN cargo install --locked just cargo-watch \
 && rm -rf "${CARGO_HOME:-/usr/local/cargo}/registry/cache"
