#!/bin/sh
set -eu

script_dir=$(dirname -- "$(readlink -f -- "$0")")
assets_dir="$script_dir/.assets"
bin_dir="$assets_dir/bin"
staged_bin="$bin_dir/crosshair-w"
rel_bin="$assets_dir/target/release/crosshair-w"

is_stale() {
    bin_path=$1
    [ ! -x "$bin_path" ] && return 0
    if [ -f "$assets_dir/Cargo.toml" ]; then
        [ "$assets_dir/Cargo.toml" -nt "$bin_path" ] && return 0
        if [ -d "$assets_dir/src" ] && [ -n "$(find "$assets_dir/src" -type f -newer "$bin_path" -print -quit 2>/dev/null)" ]; then
            return 0
        fi
    fi
    return 1
}

if ! is_stale "$staged_bin"; then
    exec "$staged_bin" "$@"
fi

if ! is_stale "$rel_bin"; then
    exec "$rel_bin" "$@"
fi

if ! command -v cargo >/dev/null 2>&1; then
    if [ -x "$staged_bin" ]; then
        exec "$staged_bin" "$@"
    fi
    printf '%s\n' 'Crosshair W v1.0 needs Rust (cargo) and GTK 4 development libraries to build from source.' \
        'Install rustup/cargo and GTK 4 dev packages (or run ./install.sh --install-deps).' >&2
    exit 1
fi

cargo build --release --manifest-path "$assets_dir/Cargo.toml"
mkdir -p -- "$bin_dir"
for b in crosshair-w crosshair-gui crosshaird crosshairctl; do
    cp -f -- "$assets_dir/target/release/$b" "$bin_dir/$b"
    chmod 755 "$bin_dir/$b"
done
rm -rf -- "$assets_dir/target"

exec "$staged_bin" "$@"
