# syntax=docker/dockerfile:1
FROM rust:1.97-slim-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/rss-reader /usr/local/bin/rss-reader

FROM debian:trixie-slim
# TLS roots for fetching Feeds, taken from the builder (no apt needed here).
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN useradd --system --uid 10001 --home-dir /data rss-reader \
    && mkdir -p /data && chown rss-reader /data
COPY --from=build /usr/local/bin/rss-reader /usr/local/bin/rss-reader
USER rss-reader
ENV RSS_READER_BIND=0.0.0.0:8080 \
    RSS_READER_DATA_DIR=/data
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["rss-reader"]
