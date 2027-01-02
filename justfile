# Developer tasks. Run `just` to list them, `just doctor` to check your setup.
# Works on Linux, macOS and Windows (PowerShell); no other shell is required.
#
# Every TEMPRO_* value below is only a default: set the variable in your
# environment to override it (the dev container does, see .devcontainer/).

set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]

compose_dev := "docker compose -f compose.dev.yml"
pg_port := env("TEMPRO_DEV_POSTGRES_PORT", "55432")

# Where the development PostgreSQL comes from: `docker` (compose.dev.yml) or
# `external` (already running, e.g. the dev container sidecar).
dev_db := env("TEMPRO_DEV_DB", "docker")

# The server connects as `tempro_dev`, a member of the non-owner `tempro_app`
# role (row-level security applies); migrations run as the owner `tempro`.
export TEMPRO_DATABASE_URL := env("TEMPRO_DATABASE_URL", "postgres://tempro_dev:tempro_dev@127.0.0.1:" + pg_port + "/tempro")
export TEMPRO_MIGRATION_DATABASE_URL := env("TEMPRO_MIGRATION_DATABASE_URL", "postgres://tempro:tempro@127.0.0.1:" + pg_port + "/tempro")
export TEMPRO_SEED_DEMO := env("TEMPRO_SEED_DEMO", "true")
export TEMPRO_LISTEN := env("TEMPRO_LISTEN", "127.0.0.1:8080")
export TEMPRO_LOG__FORMAT := env("TEMPRO_LOG__FORMAT", "pretty")

# Storage tests create and drop their own databases as this superuser.
export TEMPRO_TEST_POSTGRES_URL := env("TEMPRO_TEST_POSTGRES_URL", "postgres://tempro:tempro@127.0.0.1:" + pg_port + "/postgres")

watch := "cargo watch --why -w crates -w bin -w Cargo.toml -x 'run --locked -- serve'"
no_watch := "cargo-watch not found: running without auto-reload (install: cargo install --locked cargo-watch)"
no_deny := "cargo-deny not found: skipping (install: cargo install --locked cargo-deny)"

# List the recipes.
default:
    @{{ just_executable() }} --list --unsorted

# Database, migrations + demo data, then the server (auto-reload) and the panel.
dev: db-up panel-deps seed
    @{{ just_executable() }} _serve-and-panel

[parallel]
_serve-and-panel: server panel

[doc("Run the server, rebuilding and restarting it when the code changes.")]
[unix]
server:
    if command -v cargo-watch >/dev/null 2>&1; then {{ watch }}; else echo '{{ no_watch }}'; cargo run --locked -- serve; fi

[doc("Run the server, rebuilding and restarting it when the code changes.")]
[windows]
server:
    if (Get-Command cargo-watch -ErrorAction SilentlyContinue) { {{ watch }} } else { Write-Output '{{ no_watch }}'; cargo run --locked -- serve }

# Run the panel dev server (http://localhost:5173/panel/, proxies the API to :8080).
panel:
    pnpm --dir web/panel dev

# Install the panel dependencies (fast when they are up to date).
panel-deps:
    pnpm --dir web/panel install --frozen-lockfile --prefer-offline

# Install the dependencies of the booking page tests.
booking-deps:
    pnpm --dir web/booking install --frozen-lockfile --prefer-offline

# Start the development PostgreSQL (127.0.0.1:55432) and wait until healthy.
db-up:
    {{ if dev_db == "docker" { compose_dev + " up -d --wait" } else { "echo 'TEMPRO_DEV_DB=" + dev_db + ": using the running database'" } }}

# Apply migrations and insert the demo business (idempotent).
seed:
    cargo run --locked -- seed-demo

# Delete the development database and start over with fresh demo data.
db-reset:
    {{ if dev_db == "docker" { compose_dev + " down -v" } else { "psql \"$TEMPRO_TEST_POSTGRES_URL\" -c 'DROP DATABASE IF EXISTS tempro WITH (FORCE)' -c 'CREATE DATABASE tempro OWNER tempro'" } }}
    @{{ just_executable() }} db-up seed

# Stop the development database (data is kept; `just db-reset` deletes it).
down:
    {{ if dev_db == "docker" { compose_dev + " down" } else { "echo 'TEMPRO_DEV_DB=" + dev_db + ": nothing to stop'" } }}

# All tests but those in a browser: Rust (PostgreSQL ones against the dev database) and the web packages.
test: db-up panel-deps booking-deps
    {{ if os_family() == "windows" { "$env:TEMPRO_REQUIRE_POSTGRES_TESTS='1'; cargo test --workspace --locked" } else { "TEMPRO_REQUIRE_POSTGRES_TESTS=1 cargo test --workspace --locked" } }}
    pnpm --dir web/panel test --run
    pnpm --dir web/booking test --run

# The booking pages in Chromium, on the real server with its own SQLite (BROWSERS=chromium,firefox,webkit for more).
test-pages: booking-deps
    cargo build --locked --bin tempro
    pnpm --dir web/booking exec playwright install chromium
    pnpm --dir web/booking e2e

# The panel in Chromium, built and on the real server with its own SQLite and mail server.
test-panel: panel-deps
    cargo build --locked --bin tempro
    pnpm --dir web/panel exec playwright install chromium
    pnpm --dir web/panel e2e

# Formatting, lints (warnings are errors) and dependency policy, like CI.
check: panel-deps booking-deps lint deny
    pnpm --dir web/panel lint
    pnpm --dir web/panel typecheck
    pnpm --dir web/booking lint
    pnpm --dir web/booking typecheck

[private]
lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

[private]
[unix]
deny:
    if command -v cargo-deny >/dev/null 2>&1; then cargo deny check; else echo '{{ no_deny }}'; fi

[private]
[windows]
deny:
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) { cargo deny check } else { Write-Output '{{ no_deny }}' }

# Fetch every dependency (Rust, panel and booking pages) without starting anything.
setup:
    rustup toolchain install
    cargo fetch --locked
    pnpm --dir web/panel install --frozen-lockfile
    pnpm --dir web/booking install --frozen-lockfile

[doc("Check which tools are installed and print how to get the missing ones.")]
[unix]
[script("sh")]
doctor:
    check() { if command -v "$1" >/dev/null 2>&1; then printf '  %-12s ok\n' "$1"; else printf '  %-12s %s  %s\n' "$1" "$2" "$3"; fi; }
    echo "Required:"
    check cargo MISSING "https://rustup.rs (the pinned toolchain then installs itself)"
    if [ "${TEMPRO_DEV_DB:-docker}" = docker ]; then check docker MISSING "https://docs.docker.com/get-docker/ (Docker Desktop or Engine)"; else printf '  %-12s not needed (TEMPRO_DEV_DB=%s)\n' docker "$TEMPRO_DEV_DB"; fi
    check node MISSING "https://nodejs.org (version 24 or later)"
    check pnpm MISSING "corepack enable  (or: npm install -g pnpm)"
    echo "Optional:"
    check cargo-watch missing "cargo install --locked cargo-watch  (auto-reload in just dev)"
    check cargo-deny missing "cargo install --locked cargo-deny  (dependency policy in just check)"
    echo "Versions:"
    cargo --version 2>/dev/null || true
    node --version 2>/dev/null || true
    if [ "${TEMPRO_DEV_DB:-docker}" = docker ]; then docker info --format 'docker engine {{ '{{' }}.ServerVersion{{ '}}' }}' 2>/dev/null || echo "  docker engine is not running"; fi

[doc("Check which tools are installed and print how to get the missing ones.")]
[windows]
[extension(".ps1")]
[script("powershell.exe", "-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File")]
doctor:
    function Check($name, $label, $hint) { if (Get-Command $name -ErrorAction SilentlyContinue) { "  {0,-12} ok" -f $name } else { "  {0,-12} {1}  {2}" -f $name, $label, $hint } }
    "Required:"
    Check cargo MISSING "https://rustup.rs (the pinned toolchain then installs itself)"
    Check docker MISSING "https://docs.docker.com/get-docker/ (Docker Desktop)"
    Check node MISSING "https://nodejs.org (version 24 or later)"
    Check pnpm MISSING "corepack enable  (or: npm install -g pnpm)"
    "Optional:"
    Check cargo-watch missing "cargo install --locked cargo-watch  (auto-reload in just dev)"
    Check cargo-deny missing "cargo install --locked cargo-deny  (dependency policy in just check)"
    "Versions:"
    if (Get-Command cargo -ErrorAction SilentlyContinue) { cargo --version }
    if (Get-Command node -ErrorAction SilentlyContinue) { node --version }
    if (Get-Command docker -ErrorAction SilentlyContinue) { docker info --format 'docker engine {{ '{{' }}.ServerVersion{{ '}}' }}' 2>$null; if ($LASTEXITCODE -ne 0) { "  docker engine is not running" } }
