#!/bin/sh
set -eu

main() {
    script_dir=$(dirname -- "$(readlink -f -- "$0")")

    explicit_repo=${CROSSHAIR_REPO_URL:-}
    branch=""
    install_policy="auto"
    dep_flag=""
    check_only=0

    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help)
                cat <<'EOF'
Usage: ./update.sh [OPTIONS]

Update Crosshair W to the latest version.
If Crosshair W is installed, the installation is updated automatically.
If you only use ./run.sh without installing, only the local folder is updated and rebuilt.

Options:
  --repo URL      Git repository URL to pull/clone from if not in a git checkout
  --branch NAME   Git branch to track when updating
  --check         Check if an update is available without modifying files
  --install       Also install/update in ~/.local even if not yet installed
  --no-install    Only update this folder; skip updating any installation
  --no-deps       Skip dependency checks if re-running install.sh
  -h, --help      Show this help message
EOF
                exit 0
                ;;
            --repo)
                shift
                if [ $# -eq 0 ] || [ -z "$1" ]; then
                    printf 'Error: --repo requires a URL.\n' >&2
                    exit 1
                fi
                explicit_repo=$1
                ;;
            --repo=*)
                explicit_repo=${1#--repo=}
                ;;
            --branch)
                shift
                if [ $# -eq 0 ] || [ -z "$1" ]; then
                    printf 'Error: --branch requires a branch name.\n' >&2
                    exit 1
                fi
                branch=$1
                ;;
            --branch=*)
                branch=${1#--branch=}
                ;;
            --check)
                check_only=1
                ;;
            --install)
                install_policy="always"
                ;;
            --no-install)
                install_policy="never"
                ;;
            --no-deps)
                dep_flag="--no-deps"
                ;;
            *)
                printf 'Unknown option: %s (see --help)\n' "$1" >&2
                exit 1
                ;;
        esac
        shift
    done

    user_data_home=${XDG_DATA_HOME:-$HOME/.local/share}
    user_info="$user_data_home/crosshair-w/app/.assets/.install-info"
    sys_info="/usr/local/share/crosshair-w/app/.assets/.install-info"

    recorded_source=""
    recorded_repo=""
    installed_mode=""
    installed_prefix=""

    for info_file in "$script_dir/.assets/.install-info" "$user_info" "$sys_info"; do
        if [ -f "$info_file" ]; then
            while IFS='=' read -r k v; do
                case "$k" in
                    INSTALL_MODE) [ -z "$installed_mode" ] && installed_mode=$v ;;
                    PREFIX) [ -z "$installed_prefix" ] && installed_prefix=$v ;;
                    SOURCE_DIR) [ -z "$recorded_source" ] && recorded_source=$v ;;
                    REPO_URL) [ -z "$recorded_repo" ] && recorded_repo=$v ;;
                esac
            done < "$info_file"
        fi
    done

    repo_url=${explicit_repo:-$recorded_repo}

    target_dir="$script_dir"
    if [ ! -d "$target_dir/.git" ] && [ -n "$recorded_source" ] && [ -d "$recorded_source/.git" ]; then
        target_dir="$recorded_source"
    fi

    update_via_git() {
        dir=$1
        if ! command -v git >/dev/null 2>&1; then
            printf 'Error: git is required to update a git checkout.\n' >&2
            exit 1
        fi
        if [ -n "$(git -C "$dir" status --porcelain --untracked-files=no)" ]; then
            printf 'Error: uncommitted changes in %s. Commit or stash them before updating.\n' "$dir" >&2
            exit 1
        fi
        before=$(git -C "$dir" rev-parse HEAD)
        if [ "$check_only" -eq 1 ]; then
            if [ -n "$explicit_repo" ]; then
                git -C "$dir" fetch --quiet "$explicit_repo" ${branch:+"$branch"}
                remote_head=$(git -C "$dir" rev-parse FETCH_HEAD)
            else
                git -C "$dir" fetch --quiet
                remote_head=$(git -C "$dir" rev-parse '@{u}' 2>/dev/null || printf '%s' "$before")
            fi
            if [ "$before" = "$remote_head" ]; then
                printf 'Already up to date (%s).\n' "$(printf '%.7s' "$before")"
            else
                printf 'Update available: %s -> %s\n' "$(printf '%.7s' "$before")" "$(printf '%.7s' "$remote_head")"
            fi
            exit 0
        fi

        if [ -n "$explicit_repo" ]; then
            git -C "$dir" pull --ff-only "$explicit_repo" ${branch:+"$branch"}
        elif [ -n "$branch" ]; then
            git -C "$dir" pull --ff-only origin "$branch"
        else
            git -C "$dir" pull --ff-only
        fi
        after=$(git -C "$dir" rev-parse HEAD)
        if [ "$before" = "$after" ]; then
            printf 'Already up to date (%s).\n' "$(printf '%.7s' "$after")"
        else
            printf 'Updated %s -> %s.\n' "$(printf '%.7s' "$before")" "$(printf '%.7s' "$after")"
        fi
    }

    update_via_clone() {
        if [ -z "$repo_url" ]; then
            printf 'Error: %s is not a git checkout and no repository URL is configured.\n' "$target_dir" >&2
            printf 'Clone from GitHub with git, or run: ./update.sh --repo <https://github.com/USER/Crosshair-W.git>\n' >&2
            exit 1
        fi
        if [ "$check_only" -eq 1 ]; then
            printf 'Checking remote %s...\n' "$repo_url"
            git ls-remote "$repo_url" "${branch:-HEAD}"
            exit 0
        fi
        if ! command -v git >/dev/null 2>&1; then
            printf 'Error: git is required to fetch updates from %s.\n' "$repo_url" >&2
            exit 1
        fi
        tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/crosshair-update.XXXXXX")
        cleanup_tmp() { rm -rf -- "$tmp_dir"; }
        trap cleanup_tmp EXIT INT TERM

        if [ -n "$branch" ]; then
            git clone --depth 1 --branch "$branch" "$repo_url" "$tmp_dir/repo"
        else
            git clone --depth 1 "$repo_url" "$tmp_dir/repo"
        fi

        if [ ! -f "$tmp_dir/repo/.assets/Cargo.toml" ] || [ ! -f "$tmp_dir/repo/run.sh" ]; then
            printf 'Error: downloaded repository does not look like Crosshair W.\n' >&2
            exit 1
        fi

        mkdir -p -- "$target_dir/.assets" "$target_dir/.github"
        for root_item in run.sh install.sh uninstall.sh update.sh .gitignore; do
            if [ -f "$tmp_dir/repo/$root_item" ]; then
                cp -f -- "$tmp_dir/repo/$root_item" "$target_dir/$root_item"
            fi
        done
        for asset_item in \
            Cargo.toml Cargo.lock LICENSE \
            crosshair-w io.github.crosshair_w.desktop \
            crosshair-w.svg crosshair-w.png crosshair-w-logo.svg \
            config.example.toml; do
            if [ -f "$tmp_dir/repo/.assets/$asset_item" ]; then
                cp -f -- "$tmp_dir/repo/.assets/$asset_item" "$target_dir/.assets/$asset_item"
            fi
        done
        rm -rf -- "$target_dir/.assets/src"
        cp -R -- "$tmp_dir/repo/.assets/src" "$target_dir/.assets/src"
        if [ -d "$tmp_dir/repo/.assets/tests" ]; then
            rm -rf -- "$target_dir/.assets/tests"
            cp -R -- "$tmp_dir/repo/.assets/tests" "$target_dir/.assets/tests"
        fi
        if [ -d "$tmp_dir/repo/.github" ]; then
            rm -rf -- "$target_dir/.github"
            cp -R -- "$tmp_dir/repo/.github" "$target_dir/.github"
        fi
        trap - EXIT INT TERM
        cleanup_tmp
        printf 'Updated files from %s.\n' "$repo_url"
    }

    if [ -d "$target_dir/.git" ]; then
        update_via_git "$target_dir"
    else
        update_via_clone
    fi

    for executable in run.sh install.sh uninstall.sh update.sh; do
        if [ -f "$target_dir/$executable" ]; then
            chmod +x "$target_dir/$executable"
        fi
    done
    if [ -f "$target_dir/.assets/crosshair-w" ]; then
        chmod +x "$target_dir/.assets/crosshair-w"
    fi

    should_install=0
    if [ "$install_policy" = "always" ]; then
        should_install=1
    elif [ "$install_policy" = "auto" ] && [ -n "$installed_mode" ]; then
        should_install=1
    fi

    if [ "$should_install" -eq 1 ]; then
        case "$installed_mode" in
            system)
                if [ "$(id -u)" -eq 0 ]; then
                    "$target_dir/install.sh" --system ${dep_flag:+"$dep_flag"}
                else
                    sudo "$target_dir/install.sh" --system ${dep_flag:+"$dep_flag"}
                fi
                ;;
            prefix)
                "$target_dir/install.sh" --prefix "$installed_prefix" ${dep_flag:+"$dep_flag"}
                ;;
            *)
                "$target_dir/install.sh" --user ${dep_flag:+"$dep_flag"}
                ;;
        esac
    else
        if [ -f "$target_dir/.assets/Cargo.toml" ] && command -v cargo >/dev/null 2>&1; then
            cargo build --release --manifest-path "$target_dir/.assets/Cargo.toml"
            mkdir -p -- "$target_dir/.assets/bin"
            for b in crosshair-w crosshair-gui crosshaird crosshairctl; do
                cp -f -- "$target_dir/.assets/target/release/$b" "$target_dir/.assets/bin/$b"
                chmod 755 "$target_dir/.assets/bin/$b"
            done
            rm -rf -- "$target_dir/.assets/target"
        fi
        printf 'Ready to run directly with: %s/run.sh\n' "$target_dir"
    fi
}

main "$@"
