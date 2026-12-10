#!/usr/bin/env bash
# Fails if zettel-scan-core depends (directly or transitively, on any target)
# on networking, async runtimes or platform crates: the core is sans-IO.
set -euo pipefail

forbidden=(
    # async runtimes
    tokio async-std smol mio
    # networking
    reqwest hyper h2 ureq curl isahc surf socket2
    # platform bindings
    jni ndk objc2 dioxus
)

deps=$(cargo tree --locked -p zettel-scan-core --target all -e normal,build \
    --prefix none --format '{p}' | awk '{ print $1 }' | sort -u)

found=()
for crate in "${forbidden[@]}"; do
    if grep -qxF "$crate" <<<"$deps"; then
        found+=("$crate")
    fi
done

if ((${#found[@]})); then
    echo "zettel-scan-core must stay free of I/O and platform crates, but depends on:" >&2
    printf '  %s\n' "${found[@]}" >&2
    echo "see: cargo tree -p zettel-scan-core --target all -i <crate>" >&2
    exit 1
fi
