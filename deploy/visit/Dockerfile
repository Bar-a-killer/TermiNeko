FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY assets/ ./assets/
COPY src/ ./src/
RUN cargo build --release --locked --bin neko-visit-service

FROM debian:stable-slim
COPY --from=build /src/target/release/neko-visit-service /usr/local/bin/neko-visit-service
USER 65534:65534
CMD ["neko-visit-service", "--host", "0.0.0.0", "--port", "8765"]
