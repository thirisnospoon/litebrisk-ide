# The Linux release build environment: Ubuntu 22.04, so the program needs glibc 2.35 and
# runs on that and later distributions, whatever system builds it. Used by
# scripts/package-linux.sh.
FROM ubuntu:22.04

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl git build-essential pkg-config clang cmake \
        libssl-dev libfontconfig-dev libfreetype-dev libwayland-dev libx11-xcb-dev \
        libxkbcommon-x11-dev libxkbcommon-dev libvulkan-dev libzstd-dev libsqlite3-dev \
        libasound2-dev python3 python3-pip \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION=stable
ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- -y --profile minimal --default-toolchain "$RUST_VERSION" \
    && chmod -R a+rX /opt/rustup /opt/cargo
