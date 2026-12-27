# syntax=docker/dockerfile:1
FROM rust:1.88-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked --bin lumen-mcp

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 lumen
COPY --from=build /src/target/release/lumen-mcp /usr/local/bin/lumen-mcp
ENV HOME=/home/lumen
USER lumen
ENTRYPOINT ["lumen-mcp"]
CMD ["stdio"]
