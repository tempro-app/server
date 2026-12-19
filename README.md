# tempro server

Server of [tempro](https://github.com/tempro-app), an open-source (AGPL-3.0)
booking platform for hair salons and barbershops with 0% commission.

One Rust binary is meant to run everywhere: the multi-tenant cloud, the hub,
and self-hosted installs. Today it ships as a Docker image; native installers
for Windows, Linux and macOS are planned. In Kubernetes the same
image runs with different roles (`--role api|realtime|worker|hub`); self-hosted
installs run every role in one process (`--role all`).

> **Status: early development.** Nothing here is production ready yet.

## Repository layout

Design overview: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

| Path | Status | Contents |
|---|---|---|
| `crates/core` | working | Pure domain (no IO): time ranges, weekly schedules (DST aware), appointments and the availability engine (slot listing, single-start validation, "any professional", booking policies). The persistence-side double-booking guard is specified in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Strict TDD, 100% line coverage enforced in CI, mutation tested. |
| `crates/api` | working | HTTP adapter (axum): `/healthz`, `/readyz`, `/v1/meta`, and a layer that adds the business site security headers. The rest of the `/v1` API and public pages are planned. |
| `crates/sites` | started | Business website rendering: sandboxed MiniJinja templates, allowlist HTML sanitizer, trusted page head, theme stylesheet and security headers. Site routes are planned. |
| `crates/storage` | started | Parses the database URL (SQLite or PostgreSQL). Adapters and migrations are planned. |
| `crates/identity` | planned | Token verification; OIDC issuance on the hub. |
| `crates/hub`, `crates/hub-client` | planned | Hub module and the client instances use to talk to it. |
| `crates/notify`, `crates/jobs` | planned | Notifications and the database-backed job queue. |
| `bin/tempro` | working | CLI: `serve`, `migrate` (no migrations yet), `--version`. Only the HTTP probes and `/v1/meta` run today; the `realtime`, `worker` and `hub` roles are accepted but not implemented. |
| `web/panel` | started | Business panel skeleton (Vite + React + TypeScript), to be embedded in the binary. |
| `api/openapi.yaml` | working | HTTP contract of the endpoints above. |

## Requirements

- Rust (the exact toolchain is pinned in `rust-toolchain.toml`; `rustup` installs it automatically)
- Node.js 24+ and pnpm (only for `web/panel`)
- Docker (optional)

## Running tests

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo nextest run --workspace --all-features --locked   # or: cargo test --workspace --locked

# Domain coverage (requires cargo-llvm-cov); same gate as CI
cargo llvm-cov --package tempro-core --locked --fail-under-lines 100 --summary-only

# Domain mutation testing (requires cargo-mutants; run before merging core changes)
cargo mutants --package tempro-core --file 'crates/core/src/**/*.rs'
# On Windows add --gitignore true (node_modules symlinks under web/ break the copy)
```

Coverage is measured in lines and regions on the stable toolchain. Branch
coverage (`--branch`) needs a nightly toolchain and is not part of the stable
gate.

```sh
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

Choose exactly one of `sqlite` or `postgres` (they share the published port
and the data volume); `proxy` adds Caddy with automatic HTTPS. The
`postgres` profile refuses to start until `POSTGRES_PASSWORD` is set.

| Variable | Default | Meaning |
|---|---|---|
| `TEMPRO_HTTP_BIND` | `127.0.0.1` | Host address tempro's plain HTTP port is published on. Keep the default so it is never exposed to the network; set `0.0.0.0` only to reach tempro without the proxy, for example inside a salon's trusted LAN. |
| `TEMPRO_HTTP_PORT` | `8080` | Host port for it (the container always listens on 8080). |
| `TEMPRO_SHUTDOWN__DRAIN_DELAY_SECS` | `0` | Seconds to keep serving after `/readyz` turns unavailable on shutdown. |
| `TEMPRO_SHUTDOWN__TIMEOUT_SECS` | `20` | Upper bound, in seconds, for in-flight requests once the listener closes. |

On shutdown (SIGTERM or Ctrl+C) `/readyz` turns unavailable first, the server
keeps serving for the drain delay, then it stops accepting connections and
waits at most the shutdown timeout for in-flight requests. A second signal
exits immediately. Compose gives the containers a 30 s `stop_grace_period`
before Docker kills them; keep it above drain delay + timeout.

The image (`ghcr.io/tempro-app/tempro`) is distroless, runs as a non-root user
and works with a read-only root filesystem; only `/data` is writable.

## Security of business sites

Business websites are rendered from templates contributed to the
[templates repository](https://github.com/tempro-app/templates). Its validator
is only an early warning for contributors; the server treats every template as
untrusted and protects each page with three independent layers
(`crates/sites`):

1. **Sandboxed rendering.** Templates are loaded from an in-memory set (no
   filesystem loader, so `include`/`extends`/`import` cannot leave the set and
   names with `..`, absolute paths or backslashes are rejected). HTML
   autoescaping is forced, the `safe` filter is removed, missing values are
   errors (truthiness checks of optional fields still work), and fuel,
   recursion and output size limits stop runaway templates. A `safe_url`
   filter is available to template authors.
2. **Allowlist sanitizer.** Every rendered body passes through
   [ammonia](https://github.com/rust-ammonia/ammonia) with an allowlist of
   layout, text, list, table and image elements. Only `https:`, `tel:` and
   `mailto:` URLs, fragments and same-site relative URLs survive (checked after
   entity decoding, so whitespace, tabs and mixed case cannot hide
   `javascript:`). Scripts, event handlers, `<style>` and `style`, iframes
   (maps are plain links), forms, SVG, MathML, `<meta>`, `<base>` and
   `<link>` are removed, and links get `rel="noopener noreferrer"`. The
   template's `<head>` is discarded: the server builds the document head from
   validated data, and theme options (colors) are served as a generated
   stylesheet instead of inline CSS.
3. **Security headers.** Site responses carry a strict
   Content-Security-Policy (`default-src 'none'`; images, styles and fonts only
   from the server; `base-uri`, `form-action` and `frame-ancestors` set to
   `'none'`), `X-Content-Type-Options: nosniff`, `Referrer-Policy:
   same-origin`, `X-Frame-Options: DENY` and same-origin COOP/CORP.

A regression suite (`crates/sites/tests`) replays every known bypass of the
templates validator, renders the real `classic-barber` template and runs a
property test with hostile business data.

## Contributing

Read the organization [contributing guide](https://github.com/tempro-app/.github/blob/main/CONTRIBUTING.md).
Contributions require signing the [CLA](https://github.com/tempro-app/.github/blob/main/CLA.md).
We work test-first: write the failing test, make it pass, then refactor.

## License

[GNU Affero General Public License v3.0](LICENSE).
