# CoMind server image (Railway, Fly, any container host).
FROM rust:1-slim AS build
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake clang pkg-config \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations
RUN cargo build --release --locked -p comind-server

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/comind-server /usr/local/bin/comind-server
ENV HOST=0.0.0.0 \
    PORT=8787 \
    LOG_FORMAT=json \
    RUST_LOG=info,sqlx=warn
EXPOSE 8787
USER nonroot
ENTRYPOINT ["/usr/local/bin/comind-server"]
