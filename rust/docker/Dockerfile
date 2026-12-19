# syntax=docker/dockerfile:1
#
# orcd for a server: the daemon, git, ssh and Claude Code. Build from rust/:
#
#   docker build -f docker/Dockerfile -t orc .
#
# See rust/docker/README.md for running it.

# ── Build: compile orcd for the target platform on the build machine ──────────
# Cross-compiling (rather than emulating the target) keeps arm64 builds fast.
FROM --platform=$BUILDPLATFORM rust:1-slim-bookworm AS build
ARG TARGETARCH
ARG BUILDARCH
WORKDIR /src

RUN set -eux; \
    case "$TARGETARCH" in \
      amd64) triple=x86_64-unknown-linux-gnu; gcc=x86_64-linux-gnu-gcc; pkgs="gcc-x86-64-linux-gnu libc6-dev-amd64-cross" ;; \
      arm64) triple=aarch64-unknown-linux-gnu; gcc=aarch64-linux-gnu-gcc; pkgs="gcc-aarch64-linux-gnu libc6-dev-arm64-cross" ;; \
      *) echo "unsupported architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    if [ "$TARGETARCH" = "$BUILDARCH" ]; then pkgs=""; gcc=gcc; fi; \
    apt-get update; \
    apt-get install -y --no-install-recommends $pkgs; \
    rm -rf /var/lib/apt/lists/*; \
    rustup target add "$triple"; \
    echo "$triple" > /triple; \
    printf '%s\n' \
      "export CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_LINKER=$gcc" \
      "export CC_$(echo "$triple" | tr '-' '_')=$gcc" > /cross-env

COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    set -eux; \
    . /cross-env; \
    triple="$(cat /triple)"; \
    cargo build --release --locked -p orcd --bin orcd --target "$triple"; \
    cp "target/$triple/release/orcd" /orcd

# ── Runtime ───────────────────────────────────────────────────────────────────
FROM debian:bookworm-slim

# Claude Code's release channel or version ("stable", "latest" or "2.1.0").
ARG CLAUDE_CODE_VERSION=stable

RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      ca-certificates curl git openssh-client tini; \
    rm -rf /var/lib/apt/lists/*

# Claude Code's own installer puts it under $HOME; it is copied onto PATH so a
# volume over the home folder can never hide or pin it. The image is what
# updates it, so its self-updater is off.
RUN set -eux; \
    export HOME=/tmp/claude-install; \
    curl -fsSL https://claude.ai/install.sh | bash -s "$CLAUDE_CODE_VERSION"; \
    cp -L "$HOME/.local/bin/claude" /usr/local/bin/claude; \
    rm -rf /tmp/claude-install; \
    claude --version

COPY --from=build /orcd /usr/local/bin/orcd

# A normal user: agents run commands. The folders exist (and are the user's)
# before any volume is mounted on them, so a new named volume starts out
# writable by it.
RUN set -eux; \
    useradd --create-home --uid 1000 --shell /bin/bash orc; \
    mkdir -p /data /home/orc/.claude /home/orc/.ssh; \
    chown -R orc:orc /data /home/orc; \
    chmod 700 /home/orc/.ssh

USER orc
WORKDIR /home/orc

ENV ORC_HOME=/data \
    ORC_LISTEN=0.0.0.0:3301 \
    ORC_ALLOW_INSECURE_HTTP=1 \
    CLAUDE_CONFIG_DIR=/home/orc/.claude \
    DISABLE_AUTOUPDATER=1

VOLUME ["/data", "/home/orc/.claude"]
EXPOSE 3301

# `orcd status` reads the run file and asks the daemon's /healthz.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD ["orcd", "status"]

# tini is PID 1: it reaps orphaned processes, and when orcd exits for any
# reason the container stops, ending every agent process in it.
ENTRYPOINT ["tini", "--", "orcd"]
CMD ["serve"]
