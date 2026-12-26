FROM rust:1.86-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --profile release-fast --bins

FROM node:22-bookworm-slim AS console-builder
WORKDIR /src/console
COPY console/package*.json ./
RUN npm ci
COPY console/ ./
RUN npm run build

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git && rm -rf /var/lib/apt/lists/*
RUN groupadd --gid 10001 t3pt && useradd --uid 10001 --gid 10001 --home-dir /var/lib/t3pt --create-home t3pt
COPY --from=builder /src/target/release-fast/t3pt /usr/local/bin/t3pt
COPY --from=builder /src/target/release-fast/t3pt-server /usr/local/bin/t3pt-server
COPY --from=builder /src/target/release-fast/t3pt-worker /usr/local/bin/t3pt-worker
COPY --from=builder /src/target/release-fast/t3pt-mcp /usr/local/bin/t3pt-mcp
COPY --from=console-builder /src/console/dist /usr/share/t3pt/console
RUN mkdir -p /var/lib/t3pt/artefacts && chown -R t3pt:t3pt /var/lib/t3pt
USER 10001:10001
ENV HOME=/var/lib/t3pt \
    T3PT_HOME=/var/lib/t3pt \
    T3PT_ARTEFACT_DIR=/var/lib/t3pt/artefacts \
    T3PT_CONSOLE_DIR=/usr/share/t3pt/console \
    T3PT_BIND=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/t3pt-server"]
