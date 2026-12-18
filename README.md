# tempro server

Server of [tempro](https://github.com/tempro-app), an open-source (AGPL-3.0)
booking platform for hair salons and barbershops with 0% commission.

One Rust binary runs everywhere: the multi-tenant cloud, the hub, and
self-hosted installs (Docker, Windows, Linux, macOS). In Kubernetes the same
image runs with different roles (`--role api|realtime|worker|hub`); self-hosted
installs run every role in one process (`--role all`).

> **Status: early development.** Nothing here is production ready yet.

## Repository layout

| Path | Contents |
|---|---|
| `crates/core` | Pure domain (no IO): time ranges, schedules, availability, policies. Strict TDD, 100% line coverage enforced in CI. |
| `crates/storage` | SQLite and PostgreSQL adapters. |
| `crates/api` | HTTP adapter (axum): probes, `/v1` API, public pages. |
| `crates/identity` | Token verification; OIDC issuance on the hub. |
| `crates/hub`, `crates/hub-client` | Hub module and the client instances use to talk to it. |
| `crates/notify`, `crates/jobs` | Notifications and the database-backed job queue. |
| `bin/tempro` | CLI: `serve`, `migrate`, `--version`. |
| `web/panel` | Business panel (Vite + React + TypeScript), to be embedded in the binary. |
| `api/openapi.yaml` | HTTP contract. |

## Requirements

- Rust (the exact toolchain is pinned in `rust-toolchain.toml`; `rustup` installs it automatically)
- Node.js 24+ and pnpm (only for `web/panel`)
- Docker (optional)

## Running tests

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # or: cargo nextest run --workspace

# Domain coverage (requires cargo-llvm-cov)
cargo llvm-cov --package tempro-core --fail-under-lines 100

# Panel
cd web/panel
pnpm install
pnpm lint && pnpm typecheck && pnpm test --run
```

## Running locally

```sh
cargo run -- serve --role all          # http://localhost:8080/healthz
cargo run -- serve --role api,realtime # roles can be combined
cargo run -- --help
```

Configuration comes from defaults, an optional TOML file (`--config tempro.toml`)
and `TEMPRO_*` environment variables (nested keys use `__`, e.g.
`TEMPRO_LOG__FORMAT=json`). See [.env.example](.env.example).

## Docker

```sh
cp .env.example .env    # edit it; .env is never committed
docker compose up -d    # profile from COMPOSE_PROFILES: sqlite, postgres, proxy
```

The image (`ghcr.io/tempro-app/tempro`) is distroless, runs as a non-root user
and works with a read-only root filesystem; only `/data` is writable.

## Contributing

Read the organization [contributing guide](https://github.com/tempro-app/.github/blob/main/CONTRIBUTING.md).
Contributions require signing the [CLA](https://github.com/tempro-app/.github/blob/main/CLA.md).
We work test-first: write the failing test, make it pass, then refactor.

## License

[GNU Affero General Public License v3.0](LICENSE).
