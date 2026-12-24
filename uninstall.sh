#!/bin/sh
set -eu

main() {
    script_dir=$(dirname -- "$(readlink -f -- "$0")")

    mode=""
    prefix=""
    purge=0

    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help)
                cat <<'EOF'
Usage: ./uninstall.sh [OPTIONS]

Uninstall Crosshair W v1.0.
By default, your saved designs and settings in ~/.config/crosshair-w are kept.

Options:
  --user          Uninstall from ~/.local (default)
  --system        Uninstall from /usr/local (requires root)
  --prefix DIR    Uninstall from custom prefix DIR
  --purge         Also delete ~/.config/crosshair-w (configs & presets)
  -h, --help      Show this help message
EOF
                exit 0
                ;;
            --user)
                mode="user"
                ;;
            --system)
                mode="system"
                ;;
            --prefix)
                shift
                if [ $# -eq 0 ] || [ -z "$1" ]; then
                    printf 'Error: --prefix requires a directory argument.\n' >&2
                    exit 1
                fi
                mode="prefix"
                prefix=$1
                ;;
            --prefix=*)
                mode="prefix"
                prefix=${1#--prefix=}
                ;;
            --purge)
                purge=1
                ;;
            *)
                printf 'Unknown option: %s (see --help)\n' "$1" >&2
                exit 1
                ;;
        esac
        shift
    done

    if [ -z "$mode" ]; then
        if [ "$(id -u)" -eq 0 ]; then
            mode="system"
        else
            mode="user"
        fi
    fi

    if [ "$mode" = "system" ]; then
        if [ "$(id -u)" -ne 0 ]; then
            printf 'Error: --system requires root privileges (try: sudo ./uninstall.sh --system).\n' >&2
            exit 1
        fi
        prefix="/usr/local"
        bin_dir="$prefix/bin"
        data_home="$prefix/share"
    elif [ "$mode" = "prefix" ]; then
        if [ -d "$prefix" ]; then
            prefix=$(readlink -f -- "$prefix")
        fi
        bin_dir="$prefix/bin"
        data_home="$prefix/share"
    else
        bin_dir=${XDG_BIN_HOME:-$HOME/.local/bin}
        data_home=${XDG_DATA_HOME:-$HOME/.local/share}
        prefix="$HOME/.local"
    fi

    app_dir="$data_home/crosshair-w/app"
    desktop_dir="$data_home/applications"
    icon_scalable_dir="$data_home/icons/hicolor/scalable/apps"
    icon_png_dir="$data_home/icons/hicolor/256x256/apps"
    config_home=${XDG_CONFIG_HOME:-$HOME/.config}

    for ctl in \
        "$bin_dir/crosshairctl" \
        "$script_dir/.assets/bin/crosshairctl" \
        "$script_dir/.assets/target/release/crosshairctl" \
        "$script_dir/.assets/target/debug/crosshairctl" \
        "$app_dir/.assets/bin/crosshairctl"; do
        if [ -x "$ctl" ]; then
            "$ctl" quit >/dev/null 2>&1 || true
            break
        fi
    done

    rm -f -- \
        "$bin_dir/crosshair-w" \
        "$bin_dir/crosshair-gui" \
        "$bin_dir/crosshaird" \
        "$bin_dir/crosshairctl" \
        "$desktop_dir/io.github.crosshair_w.desktop" \
        "$desktop_dir/io.github.crosshair-w.settings.desktop" \
        "$desktop_dir/crosshair-w.desktop" \
        "$config_home/autostart/io.github.crosshair_w.desktop" \
        "$icon_scalable_dir/crosshair-w.svg" \
        "$icon_png_dir/crosshair-w.png"
    rm -rf -- "$app_dir"
    rmdir "$data_home/crosshair-w" 2>/dev/null || true

    if [ "$purge" -eq 1 ]; then
        rm -rf -- "$config_home/crosshair-w" "$data_home/crosshair-w"
    fi

    if command -v update-desktop-database >/dev/null 2>&1 && [ -d "$desktop_dir" ]; then
        update-desktop-database "$desktop_dir" >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1 && [ -d "$data_home/icons/hicolor" ]; then
        gtk-update-icon-cache -f -t "$data_home/icons/hicolor" >/dev/null 2>&1 || true
    fi
    if command -v kbuildsycoca6 >/dev/null 2>&1; then
        kbuildsycoca6 >/dev/null 2>&1 || true
    fi

    printf 'Uninstalled Crosshair W from %s.\n' "$prefix"
    if [ "$purge" -eq 1 ]; then
        printf 'Removed user configuration in %s/crosshair-w.\n' "$config_home"
    else
        printf 'User configuration in ~/.config/crosshair-w was kept (pass --purge to remove it).\n'
    fi
}

main "$@"
