FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock* build.rs ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release

FROM debian:bookworm-slim
WORKDIR /app
COPY --from=build /app/target/release/weather-center /usr/local/bin/weather-center
COPY static ./static
CMD ["weather-center"]
