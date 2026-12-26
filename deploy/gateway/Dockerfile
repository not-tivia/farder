# The browser gateway as a container (see docker-compose.yml next to this file).
# From the repo root:  docker build -f deploy/gateway/Dockerfile -t farder-gateway .
FROM rust:1-slim-bookworm AS builder
WORKDIR /build
COPY . .
RUN cargo build --release -p farder-gateway

FROM debian:bookworm-slim
RUN useradd -r -u 10001 gateway
COPY --from=builder /build/target/release/farder-gateway /usr/local/bin/farder-gateway
USER gateway
ENTRYPOINT ["/usr/local/bin/farder-gateway"]
