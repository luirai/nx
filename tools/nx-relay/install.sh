#!/bin/sh
# Run from a reviewed source archive with Node 22 and npm in PATH.
set -eu
cd "$(dirname "$0")"
stage_release() {
    install -m 644 server.mjs invite.mjs ../../contracts/routes.json package*.json nx-relay.service "$1/"
    install -d "$1/public"
    install -m 644 ../../src/ui/tokens.css ../../src/ui/remote-mobile/index.html ../../src/ui/remote-mobile/mobile.css ../../src/ui/remote-mobile/*.js ../../src/ui/remote-mobile/manifest.webmanifest ../../src/ui/remote-mobile/nx-icon-*.png "$1/public/"
}

# Stage the same payload without touching system services or requiring root.
if [ "${1:-}" = --stage ]; then
    mkdir -- "$2"
    stage_release "$2"
    exit 0
fi
test "$(id -u)" = 0
base=/opt/nx-relay
previous=$(readlink "$base/current" || true)
activate() {
    ln -s "$1" "$base/next.$$" || return 1
    mv -Tf "$base/next.$$" "$base/current" || return 1
    install -m 644 "$1/nx-relay.service" /etc/systemd/system/ || return 1
    systemctl daemon-reload || return 1
    systemctl restart nx-relay || return 1
    curl --retry 5 --retry-connrefused --noproxy '*' -fsS http://127.0.0.1:18767/healthz
}
if [ "${1:-}" = --rollback ]; then
    target=$(readlink "$base/previous")
    test -x "$target/node"
else
    node -e 'const o=process.argv[1];if(!/^https:\/\/[a-z0-9.-]+(:[0-9]+)?$/.test(o)||new URL(o).origin!==o||process.versions.node.split(".")[0]!=="22")process.exit(1)' "${1:-}"
    command -v npm curl ss runuser >/dev/null
    if ! systemctl is-active --quiet nx-relay; then
        test -z "$(ss -H -ltn 'sport = :18767')"
    fi
    id nx-relay >/dev/null 2>&1 || useradd --system --user-group --no-create-home --shell /usr/sbin/nologin nx-relay
    install -d -m 755 "$base" "$base/releases"
    install -d -m 1770 -g nx-relay "$base/etc"
    if [ ! -f "$base/etc/hosts.json" ]; then
        install -m 640 -g nx-relay /dev/null "$base/etc/hosts.json"
        echo '{}' > "$base/etc/hosts.json"
    fi
    chown nx-relay:nx-relay "$base/etc/hosts.json"
    if [ ! -f "$base/etc/relay.env" ]; then
        install -m 640 -g nx-relay /dev/null "$base/etc/relay.env"
        echo "NX_ORIGIN=$1" > "$base/etc/relay.env"
    fi
    grep -Fxq "NX_ORIGIN=$1" "$base/etc/relay.env"
    target=$(mktemp -d "$base/releases/relay.XXXXXXXX")
    chmod 755 "$target"
    install -m 755 "$(command -v node)" "$target/node"
    stage_release "$target"
    if [ -n "$previous" ] && [ -f "$previous/server.mjs" ] && [ -d "$previous/public" ]; then
        previous_pin=$(sed -n "s/.*source.digest('hex') === '\([0-9a-f]\{64\}\)'.*/\1/p" "$previous/server.mjs")
        if [ "${#previous_pin}" -eq 64 ]; then
            ln -s "$previous/public" "$target/previous-public"
            printf '%s\n' "$previous_pin" > "$target/previous-source.sha256"
        fi
    fi
    (cd "$target" && npm ci --prefer-offline --omit=dev --ignore-scripts --no-audit --no-fund)
    runuser -u nx-relay -- "$target/node" --check "$target/server.mjs"
    runuser -u nx-relay -- test -r "$base/etc/hosts.json"
fi
if ! activate "$target"; then
    if [ -n "$previous" ]; then activate "$previous"; fi
    exit 1
fi
if [ -n "$previous" ]; then ln -sfn "$previous" "$base/previous"; fi
systemctl enable nx-relay
echo 'Import the desktop registration JSON into /opt/nx-relay/etc/hosts.json and send SIGHUP.'
