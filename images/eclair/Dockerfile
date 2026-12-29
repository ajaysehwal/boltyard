# ACINQ publishes its image only for Intel and AMD, so Boltyard puts their release on a Java runtime
# that exists for Apple silicon too. Nothing is compiled.
#
# Boltyard builds this by itself the first time an Eclair node starts.
FROM eclipse-temurin:21-jre-noble@sha256:24993b031606539deb2743c4623a63285995177fcabbf8f99378a241dddab5f7
ARG ECLAIR=eclair-node-0.14.10-2f91c40
ARG RELEASE=https://github.com/ACINQ/eclair/releases/download/v0.14.10
ARG SHA256=f2234daa68876d93cefac557f868b867a0ae862e323e5f717db3acae1b0023b1
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl jq unzip \
    && curl -fsSL -o /tmp/eclair.zip "$RELEASE/$ECLAIR-bin.zip" \
    && echo "$SHA256  /tmp/eclair.zip" | sha256sum -c - \
    && unzip -q /tmp/eclair.zip -d /opt \
    && mv "/opt/$ECLAIR" /opt/eclair \
    && ln -s /opt/eclair/bin/eclair-cli /usr/local/bin/eclair-cli \
    && apt-get purge -y unzip \
    && rm -rf /tmp/eclair.zip /var/lib/apt/lists/*
