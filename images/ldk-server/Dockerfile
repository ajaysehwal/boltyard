# LDK Server publishes no image yet, so Boltyard builds one from a pinned commit.
#
# LTO is off on purpose: this is a regtest image, and build time matters more than the last few
# percent of runtime speed.
FROM rust:1.85 AS builder
ARG LDK_SERVER_REV=e355309443c83304e517ef147dbf89a2669f94a6
WORKDIR /src
RUN git init -q . \
    && git fetch -q --depth 1 https://github.com/lightningdevkit/ldk-server "$LDK_SERVER_REV" \
    && git checkout -q FETCH_HEAD
ENV CARGO_PROFILE_RELEASE_LTO=off GIT_HASH=$LDK_SERVER_REV
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release --locked -p ldk-server -p ldk-server-cli

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/target/release/ldk-server /src/target/release/ldk-server-cli /usr/local/bin/
EXPOSE 9735 3536
ENTRYPOINT ["ldk-server"]
