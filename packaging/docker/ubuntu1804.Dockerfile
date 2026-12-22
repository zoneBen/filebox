# Build environment for armv7 binaries targeting glibc 2.27
# (Ubuntu 18.04 armhf base; compatible with Ubuntu 18.04+).
ARG BASE_IMAGE=ubuntu:18.04
FROM ${BASE_IMAGE}

ARG TARGET
ENV DEBIAN_FRONTEND=noninteractive
ENV PATH="/root/.cargo/bin:${PATH}"
ENV RUSTUP_HOME="/root/.rustup"
ENV CARGO_HOME="/root/.cargo"

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl build-essential pkg-config libfuse3-dev fuse3 file \
    && rm -rf /var/lib/apt/lists/*

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable \
    && rustup target add "${TARGET}"

WORKDIR /src
