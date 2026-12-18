# syntax=docker/dockerfile:1.7
#
# Multi-stage build of the tempro server image.
#   docker build -t ghcr.io/tempro-app/tempro:dev .
# CI currently builds linux/amd64 only (no push). Multi-arch images
# (linux/amd64 + linux/arm64) are planned in the release workflow:
#   docker buildx build --platform linux/amd64,linux/arm64 .
#
# Runtime properties: distroless (no shell, no package manager), non-root
# user, works with a read-only root filesystem; only /data is writable.

ARG RUST_VERSION=1.97.1

# ---- Build -------------------------------------------------------------------
FROM rust:${RUST_VERSION}-slim-bookworm AS build
WORKDIR /src

# TODO: add a Node stage that builds web/panel once the panel is embedded
# into the binary with rust-embed.

COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --bin tempro \
 && install -D -m 0755 target/release/tempro /out/tempro \
 && mkdir -p /out/data

# ---- Runtime -----------------------------------------------------------------
FROM gcr.io/distroless/cc-debian12:nonroot AS runtime

LABEL org.opencontainers.image.title="tempro" \
      org.opencontainers.image.description="Open-source booking platform for hair salons and barbershops" \
      org.opencontainers.image.source="https://github.com/tempro-app/server" \
      org.opencontainers.image.licenses="AGPL-3.0-only"

COPY --from=build /out/tempro /usr/local/bin/tempro
COPY --from=build --chown=65532:65532 /out/data /data

ENV TEMPRO_LISTEN=0.0.0.0:8080 \
    TEMPRO_DATABASE_URL=sqlite:///data/tempro.db?mode=rwc \
    TEMPRO_LOG__FORMAT=json

USER 65532:65532
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/tempro"]
CMD ["serve", "--role", "all"]
