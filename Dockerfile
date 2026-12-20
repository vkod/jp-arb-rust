# syntax=docker/dockerfile:1

FROM rust:1.100.1-bookworm AS builder
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY src ./src
COPY tests ./tests
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --home /var/lib/m3 --create-home --shell /usr/sbin/nologin m3 \
    && mkdir -p /data \
    && chown m3:m3 /data
COPY --from=builder /src/target/release/jp-arb-rust /usr/local/bin/jp-arb-rust
USER m3
WORKDIR /var/lib/m3
ENV PORT=8080
EXPOSE 8080
VOLUME ["/data"]
# Bind all interfaces (dual-stack on Linux) inside the container; publish the
# port only on localhost or a private overlay. Never expose an unauthenticated
# live-trading port.
CMD ["jp-arb-rust", "--bind", "::", "--port", "8080", "--db-path", "/data/jp-arb.sqlite"]
