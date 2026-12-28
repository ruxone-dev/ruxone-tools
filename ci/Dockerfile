# What the jobs use from GitHub's ubuntu-latest runner. When GitHub moves
# ubuntu-latest to a new release, change it here.
FROM docker.io/library/ubuntu:26.04
ARG RUNNER_UID=1001
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        build-essential ca-certificates curl file git perl pkg-config python3 python3-yaml \
        rsync rustup shellcheck sudo systemd unzip xz-utils zstd \
    && rm -rf /var/lib/apt/lists/* \
    && { ! getent passwd "$RUNNER_UID" >/dev/null || userdel -r "$(getent passwd "$RUNNER_UID" | cut -d: -f1)"; } \
    && useradd --create-home --uid "$RUNNER_UID" --shell /bin/bash runner \
    && echo 'runner ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/runner \
    && echo 'Defaults env_keep += "https_proxy HTTPS_PROXY SSL_CERT_FILE"' >>/etc/sudoers.d/runner
COPY --from=docker.io/library/node:24-slim /usr/local/bin/node /usr/local/bin/node
COPY --from=docker.io/library/node:24-slim /usr/local/lib/node_modules /usr/local/lib/node_modules
COPY --from=docker.io/library/docker:cli /usr/local/bin/docker /usr/local/bin/docker
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx
COPY proxy-entry.sh /opt/ci/
COPY docker-in-job /opt/ci/bin/docker
USER runner
# A new Rust release replaces the one in the image. Its files are in a lower layer,
# where rustup cannot rename them, only copy.
ENV RUSTUP_PERMIT_COPY_RENAME=1
# The volume of downloaded crates starts as a copy of this directory.
RUN rustup default stable && rustup component add clippy rustfmt && mkdir -p ~/.cargo/registry
ENV PATH=/opt/ci/bin:/home/runner/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
