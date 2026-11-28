# syntax=docker/dockerfile:1.7
# MidgardCP: one binary with the web frontend embedded. Build from the repository root:
#   docker build -f docker/Dockerfile -t midgardcp .
# Multi-arch (CI): docker buildx build --platform linux/amd64,linux/arm64 -f docker/Dockerfile .

ARG NODE_VERSION=24
ARG RUST_VERSION=1
ARG DEBIAN=trixie

# 1. Frontend → frontend/dist (pre-compressed .br/.gz next to each file)
FROM node:${NODE_VERSION}-alpine AS frontend
WORKDIR /src/frontend
RUN npm install -g pnpm@12.23.0
COPY frontend/package.json frontend/pnpm-lock.yaml ./
RUN --mount=type=cache,target=/root/.local/share/pnpm/store pnpm install --frozen-lockfile
COPY frontend/ ./
# Theme presets: the frontend tests type-check against them (../themes, as in the repository).
COPY themes /src/themes
RUN pnpm build

# 2. Rust binary, with dist/ embedded (rust-embed reads it at compile time)
FROM rust:${RUST_VERSION}-${DEBIAN} AS build
# Parallel jobs. Low by default: Easypanel builds on the game server, and a full-width release build can take
# enough memory for the kernel to kill a database. CI may raise it.
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY themes themes
COPY --from=frontend /src/frontend/dist frontend/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release --locked -p midgard-server \
    && install -m 0755 target/release/midgardcp /usr/local/bin/midgardcp

# 3. Runtime: git for realm data from a repository (data.source = "git"), CA certificates for SMTP/HTTPS
FROM debian:${DEBIAN}-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git tini \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin midgard \
    && mkdir -p /data && chown midgard:midgard /data
COPY --from=build /usr/local/bin/midgardcp /usr/local/bin/midgardcp
# Grants and companion tables for the realm databases (docs/02-rathena-integration.md).
COPY companion /usr/share/midgardcp/companion
USER midgard
WORKDIR /data
ENV MIDGARD__SERVER__BIND=0.0.0.0:8080 \
    MIDGARD__SERVER__DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 CMD ["midgardcp", "healthcheck"]
ENTRYPOINT ["tini", "--", "midgardcp"]
CMD ["serve"]
