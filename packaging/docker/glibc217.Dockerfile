# Build environment for amd64 / arm64 binaries targeting glibc 2.17+
# (compatible with Ubuntu 18.04+ and CentOS 7+).
# Usage: docker buildx build --platform <linux/amd64|linux/arm64> \
#          --build-arg BASE_IMAGE=<manylinux2014 image> --build-arg TARGET=<rust target> \
#          -f packaging/docker/glibc217.Dockerfile -t filebox-builder:<arch> .
ARG BASE_IMAGE=quay.io/pypa/manylinux2014_x86_64
FROM ${BASE_IMAGE}

ARG TARGET
ENV PATH="/root/.cargo/bin:${PATH}"
ENV RUSTUP_HOME="/root/.rustup"
ENV CARGO_HOME="/root/.cargo"

RUN yum install -y make gcc gcc-c++ pkgconfig which curl ca-certificates git \
    && (yum install -y fuse3-devel fuse3 || true)

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable \
    && rustup target add "${TARGET}"

WORKDIR /src
