# LDK Server publishes no image yet, so Boltyard builds one from a pinned commit.
#
# Everything happens in one step, so that neither the compiler nor the sources stay on the disk.
# LTO is off on purpose: this is for test networks, and build time matters more than the last few
# percent of runtime speed.
FROM debian:trixie-slim
ARG LDK_SERVER_REV=e355309443c83304e517ef147dbf89a2669f94a6
RUN set -eu; \
    tools="cargo git gcc g++ libc6-dev libssl-dev pkg-config"; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates libssl3t64 $tools; \
    git init -q /src; \
    cd /src; \
    git fetch -q --depth 1 https://github.com/lightningdevkit/ldk-server "$LDK_SERVER_REV"; \
    git checkout -q FETCH_HEAD; \
    CARGO_HOME=/src/.cargo-home CARGO_PROFILE_RELEASE_LTO=off GIT_HASH="$LDK_SERVER_REV" \
        cargo build --release --locked -p ldk-server -p ldk-server-cli; \
    install target/release/ldk-server target/release/ldk-server-cli /usr/local/bin/; \
    cd /; \
    rm -rf /src; \
    apt-get purge -y --auto-remove $tools; \
    rm -rf /var/lib/apt/lists/*
# The block server can be set only in a file. Used when the container is given its path.
RUN mkdir /etc/ldk-server \
    && printf '[esplora]\nserver_url = "https://mutinynet.com/api"\n' > /etc/ldk-server/mutinynet.toml
EXPOSE 9735 3536
ENTRYPOINT ["ldk-server"]
