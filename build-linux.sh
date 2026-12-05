#!/usr/bin/env bash
set -euo pipefail

project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
cd -- "$project_dir"

if [[ "$(uname -s)" != Linux ]]; then
    printf '%s\n' 'Run this script on Linux using a native Rust toolchain.' >&2
    exit 1
fi

case "${1:-build}" in
    build)
        export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}"
        cargo build --locked --release --bin mimicord-gui --bin mimicord
        printf 'Built mimicord-gui and mimicord in %s/release/\n' "${CARGO_TARGET_DIR:-target}"
        ;;
    test)
        cargo test --locked --lib --bin mimicord-gui --bin mimicord
        ;;
    package)
        shift
        export PKGDEST="${PKGDEST:-$project_dir/dist/linux}"
        mkdir -p -- "$PKGDEST"
        PKGDEST="$(cd -- "$PKGDEST" && pwd -P)"
        cd -- "$project_dir/packaging/arch"
        makepkg --syncdeps "$@"
        ;;
    *)
        printf 'Usage: %s [build | test | package [makepkg options]]\n' "$0" >&2
        exit 2
        ;;
esac
