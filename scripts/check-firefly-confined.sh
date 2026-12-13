#!/usr/bin/env bash
# Fails if Firefly is mentioned outside its backend module, the backend selection, docs, the
# dev container's dummy instance (and the script seeding it) and this check: nothing else may know a backend's types, endpoints or ids (PLAN.md, Phase 7).
set -euo pipefail

found=$(git grep -il firefly -- . \
    ':!*.md' \
    ':!crates/zettel-scan-core/src/backends/firefly.rs' \
    ':!crates/zettel-scan-core/src/backends/firefly/' \
    ':!crates/zettel-scan-core/src/backends.rs' \
    ':!crates/zettel-scan-core/src/config.rs' \
    ':!crates/zettel-scan-io/src/backend.rs' \
    ':!.devcontainer/' \
    ':!scripts/seed-firefly-dev.py' \
    ':!.pre-commit-config.yaml' \
    ':!scripts/check-firefly-confined.sh' || true)

if [[ -n $found ]]; then
    echo "Firefly may only be mentioned in backends/firefly, the backend selection and docs," >&2
    echo "but is in:" >&2
    sed 's/^/  /' <<<"$found" >&2
    exit 1
fi
