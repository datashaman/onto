# CI can package the Linux binary it just tested.
ARG BUILD=source
FROM rust:slim-trixie AS source
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake
WORKDIR /src
COPY Cargo.toml Cargo.lock ontology.yaml ./
COPY src src
COPY data data
RUN cargo build --locked --release && cp target/release/onto /onto

FROM scratch AS tested
COPY target/debug/onto /onto

FROM ${BUILD} AS binary
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=binary /onto /usr/local/bin/onto
COPY deploy/start.sh /start.sh
USER 65534:65534
ENTRYPOINT ["/bin/sh", "/start.sh"]
CMD ["serve"]
