#!/bin/sh
set -eu

main() {
    script_dir=$(dirname -- "$(readlink -f -- "$0")")
    assets_dir="$script_dir/.assets"

    mode=""
    prefix=""
    action="install"
    dep_mode="check"

    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help)
                cat <<'EOF'
Usage: ./install.sh [OPTIONS]

Build and install (or uninstall) Crosshair W v1.0.
Note: Installing is optional — you can always run ./run.sh directly.

Options:
  --user            Install for current user under ~/.local (default)
  --system          Install system-wide under /usr/local (requires root)
  --prefix DIR      Install under custom prefix DIR
  --uninstall       Remove installed files (keeps ~/.config/crosshair-w)
  --install-deps    Install missing system build/runtime dependencies using sudo
  --no-deps         Skip build/runtime dependency checks
  -h, --help        Show this help message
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
            --uninstall)
                action="uninstall"
                ;;
            --install-deps)
                dep_mode="install"
                ;;
            --no-deps)
                dep_mode="skip"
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
            printf 'Error: --system requires root privileges (try: sudo ./install.sh --system).\n' >&2
            exit 1
        fi
        prefix="/usr/local"
        bin_dir="$prefix/bin"
        data_home="$prefix/share"
    elif [ "$mode" = "prefix" ]; then
        mkdir -p -- "$prefix"
        prefix=$(readlink -f -- "$prefix")
        bin_dir="$prefix/bin"
        data_home="$prefix/share"
    else
        bin_dir=${XDG_BIN_HOME:-$HOME/.local/bin}
        data_home=${XDG_DATA_HOME:-$HOME/.local/share}
        prefix="$HOME/.local"
    fi

    app_dir="$data_home/crosshair-w/app"
    app_assets_dir="$app_dir/.assets"
    app_bin_dir="$app_assets_dir/bin"
    desktop_dir="$data_home/applications"
    icon_scalable_dir="$data_home/icons/hicolor/scalable/apps"
    icon_png_dir="$data_home/icons/hicolor/256x256/apps"

    stop_running_daemon() {
        was_running=0
        was_visible=0
        for ctl in \
            "$bin_dir/crosshairctl" \
            "$assets_dir/bin/crosshairctl" \
            "$assets_dir/target/release/crosshairctl" \
            "$assets_dir/target/debug/crosshairctl" \
            "$app_bin_dir/crosshairctl"; do
            [ -x "$ctl" ] || continue
            if status_json=$("$ctl" status 2>/dev/null); then
                was_running=1
                case "$status_json" in
                    *'"visible": true'*|*'"visible":true'*) was_visible=1 ;;
                esac
                "$ctl" quit >/dev/null 2>&1 || true
            fi
            break
        done
    }

    refresh_desktop_caches() {
        if command -v update-desktop-database >/dev/null 2>&1 && [ -d "$desktop_dir" ]; then
            update-desktop-database "$desktop_dir" >/dev/null 2>&1 || true
        fi
        if command -v gtk-update-icon-cache >/dev/null 2>&1 && [ -d "$data_home/icons/hicolor" ]; then
            gtk-update-icon-cache -f -t "$data_home/icons/hicolor" >/dev/null 2>&1 || true
        fi
        if command -v kbuildsycoca6 >/dev/null 2>&1; then
            kbuildsycoca6 >/dev/null 2>&1 || true
        fi
    }

    if [ "$action" = "uninstall" ]; then
        if [ -x "$script_dir/uninstall.sh" ]; then
            if [ "$mode" = "prefix" ]; then
                exec "$script_dir/uninstall.sh" --prefix "$prefix"
            else
                exec "$script_dir/uninstall.sh" "--$mode"
            fi
        fi
        stop_running_daemon
        config_home=${XDG_CONFIG_HOME:-$HOME/.config}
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
        refresh_desktop_caches
        printf 'Uninstalled Crosshair W from %s.\n' "$prefix"
        printf 'User configuration in ~/.config/crosshair-w was kept.\n'
        exit 0
    fi

    check_build_deps() {
        command -v cargo >/dev/null 2>&1 || return 1
        command -v pkg-config >/dev/null 2>&1 || return 1
        pkg-config --exists gtk4 cairo-gobject gdk-pixbuf-2.0 gio-2.0 wayland-client
    }

    install_system_deps() {
        run_root=""
        if [ "$(id -u)" -ne 0 ]; then
            if command -v sudo >/dev/null 2>&1; then
                run_root="sudo"
            else
                printf 'Error: root privileges (sudo) are needed to install system packages.\n' >&2
                return 1
            fi
        fi
        if command -v pacman >/dev/null 2>&1; then
            $run_root pacman -S --needed rust pkgconf gtk4 cairo gdk-pixbuf2 librsvg wayland
        elif command -v apt-get >/dev/null 2>&1; then
            $run_root apt-get update
            $run_root apt-get install -y cargo rustc pkg-config libgtk-4-dev libcairo2-dev libgdk-pixbuf-2.0-dev librsvg2-common libwayland-dev
        elif command -v dnf >/dev/null 2>&1; then
            $run_root dnf install -y cargo rust pkgconf-pkg-config gtk4-devel cairo-devel gdk-pixbuf2-devel librsvg2 wayland-devel
        elif command -v zypper >/dev/null 2>&1; then
            $run_root zypper install -y cargo rust pkg-config gtk4-devel cairo-devel gdk-pixbuf-devel librsvg-2-2 wayland-devel
        else
            printf 'Unsupported package manager. Install Rust (cargo), pkg-config, GTK 4 dev, Cairo dev, and Wayland dev packages manually.\n' >&2
            return 1
        fi
    }

    have_prebuilt() {
        for b in crosshair-w crosshair-gui crosshaird crosshairctl; do
            if [ ! -x "$1/$b" ]; then
                return 1
            fi
        done
        return 0
    }

    is_fresh_dir() {
        have_prebuilt "$1" || return 1
        [ ! "$assets_dir/Cargo.toml" -nt "$1/crosshair-w" ] || return 1
        [ -z "$(find "$assets_dir/src" -type f -newer "$1/crosshair-w" -print -quit 2>/dev/null)" ]
    }

    bin_source_dir=""
    if [ -f "$assets_dir/Cargo.toml" ]; then
        if is_fresh_dir "$assets_dir/bin"; then
            bin_source_dir="$assets_dir/bin"
        elif is_fresh_dir "$assets_dir/target/release"; then
            bin_source_dir="$assets_dir/target/release"
        elif [ "$dep_mode" = "skip" ] && have_prebuilt "$assets_dir/target/debug" && ! command -v cargo >/dev/null 2>&1; then
            bin_source_dir="$assets_dir/target/debug"
        else
            if [ "$dep_mode" != "skip" ] && ! check_build_deps; then
                if [ "$dep_mode" = "install" ]; then
                    install_system_deps
                elif [ -t 0 ] && [ -t 1 ]; then
                    printf 'Missing build dependencies (Rust/cargo, pkg-config, GTK 4 / Cairo / Wayland headers).\n'
                    printf 'Attempt to install system packages now? [y/N] '
                    read -r reply || reply=""
                    case "$reply" in
                        [yY]|[yY][eE][sS]) install_system_deps ;;
                        *)
                            printf 'Aborted. Install dependencies manually or pass --install-deps.\n' >&2
                            exit 1
                            ;;
                    esac
                else
                    printf 'Missing build dependencies (Rust/cargo, pkg-config, GTK 4 / Cairo / Wayland headers).\n' >&2
                    exit 1
                fi
            fi
            cargo build --release --manifest-path "$assets_dir/Cargo.toml"
            mkdir -p -- "$assets_dir/bin"
            for b in crosshair-w crosshair-gui crosshaird crosshairctl; do
                cp -f -- "$assets_dir/target/release/$b" "$assets_dir/bin/$b"
                chmod 755 "$assets_dir/bin/$b"
            done
            rm -rf -- "$assets_dir/target"
            bin_source_dir="$assets_dir/bin"
        fi
    elif have_prebuilt "$assets_dir/bin"; then
        bin_source_dir="$assets_dir/bin"
    else
        printf 'Error: could not find .assets/Cargo.toml or prebuilt binaries in %s.\n' "$script_dir" >&2
        exit 1
    fi

    for required in io.github.crosshair_w.desktop crosshair-w.svg; do
        if [ ! -f "$assets_dir/$required" ]; then
            printf 'Error: missing required asset: %s/%s\n' "$assets_dir" "$required" >&2
            exit 1
        fi
    done

    stop_running_daemon

    mkdir -p -- "$app_bin_dir" "$app_assets_dir" "$bin_dir" "$desktop_dir" "$icon_scalable_dir" "$icon_png_dir"

    if [ "$script_dir" != "$app_dir" ]; then
        for root_file in run.sh install.sh uninstall.sh update.sh; do
            if [ -f "$script_dir/$root_file" ]; then
                cp -f -- "$script_dir/$root_file" "$app_dir/$root_file"
            fi
        done
        for bin_file in crosshair-w crosshair-gui crosshaird crosshairctl; do
            cp -f -- "$bin_source_dir/$bin_file" "$app_bin_dir/$bin_file"
            chmod 755 "$app_bin_dir/$bin_file"
        done
        for asset_file in \
            crosshair-w \
            io.github.crosshair_w.desktop \
            crosshair-w.svg crosshair-w.png crosshair-w-logo.svg \
            config.example.toml LICENSE; do
            if [ -f "$assets_dir/$asset_file" ]; then
                cp -f -- "$assets_dir/$asset_file" "$app_assets_dir/$asset_file"
            fi
        done
    fi

    for sh_file in run.sh install.sh uninstall.sh update.sh; do
        [ -f "$app_dir/$sh_file" ] && chmod 755 "$app_dir/$sh_file"
    done
    [ -f "$app_assets_dir/crosshair-w" ] && chmod 755 "$app_assets_dir/crosshair-w"

    repo_url=""
    source_dir="$script_dir"
    if [ -f "$app_assets_dir/.install-info" ] && [ "$script_dir" = "$app_dir" ]; then
        while IFS='=' read -r k v; do
            case "$k" in
                SOURCE_DIR) source_dir=$v ;;
                REPO_URL) repo_url=$v ;;
            esac
        done < "$app_assets_dir/.install-info"
    fi
    if command -v git >/dev/null 2>&1 && [ -d "$source_dir/.git" ]; then
        detected_url=$(git -C "$source_dir" remote get-url origin 2>/dev/null || true)
        [ -n "$detected_url" ] && repo_url=$detected_url
    fi

    cat > "$app_assets_dir/.install-info" <<EOF
INSTALL_MODE=$mode
PREFIX=$prefix
SOURCE_DIR=$source_dir
REPO_URL=$repo_url
EOF

    for bin_file in crosshair-w crosshair-gui crosshaird crosshairctl; do
        cp -f -- "$app_bin_dir/$bin_file" "$bin_dir/$bin_file"
        chmod 755 "$bin_dir/$bin_file"
    done

    rm -f -- \
        "$desktop_dir/io.github.crosshair-w.settings.desktop" \
        "$desktop_dir/crosshair-w.desktop"

    escaped_exec=$(printf '%s' "$bin_dir/crosshair-w" | sed 's/[\\&|]/\\&/g')
    sed "s|^Exec=.*|Exec=\"$escaped_exec\"|" \
        "$assets_dir/io.github.crosshair_w.desktop" > "$desktop_dir/io.github.crosshair_w.desktop"
    chmod 644 "$desktop_dir/io.github.crosshair_w.desktop"

    cp -f -- "$assets_dir/crosshair-w.svg" "$icon_scalable_dir/crosshair-w.svg"
    chmod 644 "$icon_scalable_dir/crosshair-w.svg"
    if [ -f "$assets_dir/crosshair-w.png" ]; then
        cp -f -- "$assets_dir/crosshair-w.png" "$icon_png_dir/crosshair-w.png"
        chmod 644 "$icon_png_dir/crosshair-w.png"
    fi

    refresh_desktop_caches

    if [ "$was_running" -eq 1 ] && [ -n "${WAYLAND_DISPLAY:-}" ]; then
        "$bin_dir/crosshaird" >/dev/null 2>&1 &
        if [ "$was_visible" -eq 1 ]; then
            i=0
            while [ "$i" -lt 20 ]; do
                if "$bin_dir/crosshairctl" show >/dev/null 2>&1; then
                    break
                fi
                sleep 0.1
                i=$((i + 1))
            done
        fi
    fi

    printf 'Installed Crosshair W v1.0 to %s.\n' "$bin_dir"
    case ":${PATH:-}:" in
        *":$bin_dir:"*) ;;
        *)
            printf 'Note: %s is not in your PATH. Add this to your shell profile:\n' "$bin_dir"
            printf '  export PATH="%s:$PATH"\n' "$bin_dir"
            ;;
    esac
}

main "$@"
