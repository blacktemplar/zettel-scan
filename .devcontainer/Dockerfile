# The dev container: the toolchains of the hooks (.pre-commit-config.yaml; nightly only for rustfmt,
# whose options in rustfmt.toml are unstable), cargo-audit and cargo-insta, perf for profiling,
# Node for Zed and its external agents, and Claude Code. Everything is installed as root and owned by root, so the
# user `dev` working in the container cannot change it; there is no sudo.
FROM node:24-trixie-slim AS node
FROM ghcr.io/astral-sh/uv:0.13 AS uv

FROM debian:trixie-slim

ARG RUST_VERSION=stable

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        gh \
        git \
        less \
        linux-perf \
        pkg-config \
        procps \
        python3 \
        ripgrep \
    && rm -rf /var/lib/apt/lists/*

COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx

# for prek, which installs the Python hooks with it
COPY --from=uv /uv /uvx /usr/local/bin/

# rustup and its toolchains stay read-only; CARGO_HOME (registry, git checkouts) is set to the
# user's own below, so cargo finds the binaries through PATH
ENV RUSTUP_HOME=/usr/local/rustup \
    PATH=/usr/local/cargo/bin:$PATH
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | CARGO_HOME=/usr/local/cargo sh -s -- -y --no-modify-path --profile minimal \
            --default-toolchain "$RUST_VERSION" \
            --component clippy,rustfmt,rust-analyzer,rust-src \
    && CARGO_HOME=/usr/local/cargo rustup toolchain install nightly --profile minimal --component rustfmt \
    && chmod -R a+rX /usr/local/rustup /usr/local/cargo

# prek for the pre-commit hooks, cargo-audit (checks the dependencies for advisories, see PLAN.md),
# cargo-insta (reviews the snapshots of insta; its version follows insta's in Cargo.toml),
# cargo-warloc (counts lines of code) and rustfilt (demangles perf's reports), prebuilt where
# released so
ARG CARGO_AUDIT_VERSION=0.23.0
ARG CARGO_INSTA_VERSION=1.49.0
RUN curl -L --proto '=https' --tlsv1.2 -sSf \
        https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh \
        | CARGO_HOME=/usr/local/cargo bash \
    && CARGO_HOME=/usr/local/cargo cargo binstall -y --locked \
        prek "cargo-audit@$CARGO_AUDIT_VERSION" "cargo-insta@$CARGO_INSTA_VERSION" \
        cargo-warloc rustfilt \
    && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

# Claude Code for the terminal; Zed's Claude Agent brings its own
ARG CLAUDE_CODE_VERSION=2.1.322
RUN npm install -g "@anthropic-ai/claude-code@$CLAUDE_CODE_VERSION" && npm cache clean --force
COPY managed-settings.json /etc/claude-code/managed-settings.json

# gh with the read-only token from the host (README.md, "GitHub CLI")
COPY --chmod=755 gh /usr/local/bin/gh

# remotes keep their SSH URLs for the host (.git/config is shared and read-only here), but only HTTPS
# gets through the proxy; the repository is private, so git fetches with gh's token, which only reads
# and so cannot push
RUN git config --system url.https://github.com/.insteadOf git@github.com: \
    && git config --system --add url.https://github.com/.insteadOf ssh://git@github.com/ \
    && git config --system credential.https://github.com.helper \
        '!/usr/local/bin/gh auth git-credential'

RUN useradd --create-home --uid 1000 --shell /bin/bash dev \
    && mkdir -p /home/dev/.cargo /home/dev/.claude /home/dev/.cache \
    && chown dev:dev /home/dev/.cargo /home/dev/.claude /home/dev/.cache

ENV CARGO_HOME=/home/dev/.cargo

USER dev
WORKDIR /home/dev
