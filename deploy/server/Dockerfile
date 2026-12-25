# The community server as a container (see docker-compose.yml next to this file).
# From the repo root:  docker build -f deploy/server/Dockerfile -t farder-server .
FROM rust:1-slim-bookworm AS builder
WORKDIR /build
COPY . .
RUN cargo build --release -p farder-server

FROM debian:bookworm-slim
COPY --from=builder /build/target/release/farder-server /usr/local/bin/farder-server
WORKDIR /data
ENTRYPOINT ["/usr/local/bin/farder-server", "--db", "/data/farder-server.db", "--storage-dir", "/data/files", "--data-dir", "/data/identity", "--backup-dir", "/data/backups"]
