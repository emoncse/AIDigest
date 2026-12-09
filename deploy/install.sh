#!/bin/sh
# Installs AIDigest as a systemd service, or upgrades the installed one.
#
#   scripts/build-release        # as yourself: builds target/release/aidigest
#   sudo deploy/install.sh       # installs it and (re)starts the service
#   sudo deploy/install.sh FILE  # installs a binary built somewhere else
#
# Run it again after each build to upgrade. /etc/aidigest/aidigest.env is
# written only when it does not exist yet, so settings and secrets are kept.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
binary=${1:-$root/target/release/aidigest}
env_file=/etc/aidigest/aidigest.env
unit=/etc/systemd/system/aidigest.service
# The template's DATABASE_URL: the local server, as the aidigest user.
local_database=postgres:///aidigest?host=/run/postgresql

fail() {
    echo "install.sh: $*" >&2
    exit 1
}

[ "$(id -u)" -eq 0 ] || fail "run it as root: sudo $0"
command -v systemctl >/dev/null 2>&1 || fail "systemd is required"
[ -f "$binary" ] || fail "$binary does not exist; build it first with scripts/build-release"
version=$("$binary" --version) || fail "$binary does not run on this system"

# The account the service runs as: no home, no login shell, no password.
if ! getent passwd aidigest >/dev/null; then
    useradd --system --user-group --home-dir / --no-create-home \
        --shell "$(command -v nologin || echo /bin/false)" --comment "AIDigest gateway" aidigest
    echo "created system user aidigest"
fi

# Settings, with new secrets, on the first installation. systemd reads the file
# as root, so it stays readable by root only. The secrets are printed as soon as
# they exist, so they reach the console even if a later step fails.
install -d -m 0700 "$(dirname "$env_file")"
if [ ! -e "$env_file" ]; then
    master_key=$(head -c 32 /dev/urandom | base64)
    admin_token=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
    (
        umask 077
        sed -e "s|^MASTER_KEY=.*|MASTER_KEY=$master_key|" \
            -e "s|^ADMIN_TOKEN=.*|ADMIN_TOKEN=$admin_token|" \
            "$root/deploy/aidigest.env" >"$env_file.new"
    )
    mv "$env_file.new" "$env_file"
    printf 'created %s with new secrets:\n  ADMIN_TOKEN=%s\n  MASTER_KEY=%s\n' \
        "$env_file" "$admin_token" "$master_key"
    created_settings=yes
fi

# The database, while the settings point at the local server.
if grep -qxF "DATABASE_URL=$local_database" "$env_file"; then
    as_postgres() {
        (cd / && runuser -u postgres -- psql --no-psqlrc --quiet --tuples-only --no-align \
            --set ON_ERROR_STOP=1 "$@")
    }
    as_postgres --command 'SELECT 1' >/dev/null 2>&1 ||
        fail "cannot reach a PostgreSQL server on this machine (apt install postgresql).
To use another server, set DATABASE_URL in $env_file and run this again."
    if [ -z "$(as_postgres --command "SELECT 1 FROM pg_roles WHERE rolname = 'aidigest'")" ]; then
        as_postgres --command 'CREATE ROLE aidigest LOGIN'
        echo "created PostgreSQL role aidigest"
    fi
    if [ -z "$(as_postgres --command "SELECT 1 FROM pg_database WHERE datname = 'aidigest'")" ]; then
        as_postgres --command 'CREATE DATABASE aidigest OWNER aidigest'
        echo "created PostgreSQL database aidigest"
    fi
fi

# The binary is replaced in one step, so that it never exists half-written.
install -m 0755 "$binary" /usr/local/bin/aidigest.new
mv -f /usr/local/bin/aidigest.new /usr/local/bin/aidigest
install -m 0644 "$root/deploy/aidigest.service" "$unit"
systemctl daemon-reload
systemctl enable --quiet aidigest.service

echo "starting $version"
if ! systemctl restart aidigest.service; then
    journalctl --unit aidigest.service --lines 20 --no-pager >&2 || true
    fail "the service did not start; the log above says why"
fi

cat <<EOF

$(systemctl show --property StatusText --value aidigest.service)
  admin token   sudo grep ^ADMIN_TOKEN= $env_file
  settings      $env_file, then: sudo systemctl restart aidigest
  log           journalctl -u aidigest -f
EOF
if [ "${created_settings:-}" = yes ]; then
    cat <<EOF

Sign in to the dashboard with the ADMIN_TOKEN printed above. Back up the
MASTER_KEY, or all of $env_file: without it, the provider
keys stored in the database cannot be decrypted.
EOF
fi
