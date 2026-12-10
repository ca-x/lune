FROM node:24-bookworm-slim AS web
WORKDIR /src/web
COPY web/package*.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1.100-bookworm AS server
WORKDIR /src
COPY plugins/qbittorrent/ /src/plugins/qbittorrent/
RUN cargo build --locked --release --manifest-path plugins/qbittorrent/Cargo.toml --target-dir /build/qbittorrent
COPY Cargo.toml Cargo.lock build.rs LICENSE LICENSE-APACHE-2.0 ./
COPY src/ src/
COPY --from=web /src/web/dist /build/web
ENV LUNE_WEB_DIST=/build/web
RUN cargo build --locked --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates util-linux ffmpeg && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /app/data && chown 65532:65532 /app/data
WORKDIR /app
COPY --from=server /src/target/release/lune /usr/local/bin/lune
COPY --from=server /build/qbittorrent/release/lune-qbittorrent /usr/local/bin/lune-qbittorrent
COPY --from=server /src/plugins/qbittorrent/ /usr/share/lune/qbittorrent-source/
COPY --from=server /src/LICENSE /src/LICENSE-APACHE-2.0 /usr/share/lune/
ENV DATA_DIR=/app/data PORT=3000
EXPOSE 3000
COPY --chmod=755 scripts/container-start.sh /usr/local/bin/lune-start
ENTRYPOINT ["/usr/local/bin/lune-start"]
