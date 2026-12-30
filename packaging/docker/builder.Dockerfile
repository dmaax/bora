# Release builder for Bora (packaging/release.sh): Rust with the Linux and
# Windows (MinGW-w64) targets, NSIS for the Windows installer, minisign for
# the release signatures (D-047a), appimagetool's runtime needs (file,
# squashfs-tools), zip, and Xvfb for the smoke tests.
#
#   docker build -t bora-builder -f packaging/docker/builder.Dockerfile packaging/docker
#
# Prism builds on GitHub's runners (.github/workflows/build.yml,
# .github/actions/setup-dependencies): MSVC/MinGW on Windows, Ubuntu for the
# AppImage and portable tarball. Bora cross-builds Windows from Linux.
FROM ubuntu:24.04
ARG RUST_VERSION=1.100.1
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl git build-essential pkg-config cmake \
        gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 binutils-mingw-w64-x86-64 \
        nsis minisign zip unzip file squashfs-tools desktop-file-utils appstream \
        libfontconfig-dev libfreetype-dev libxkbcommon-dev libwayland-dev \
        libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl-dev libegl-dev \
        libdbus-1-dev xvfb xauth xdotool x11-utils python3 \
        libxkbcommon-x11-0 libgl1-mesa-dri libglx-mesa0 libegl1 fonts-dejavu-core binutils \
    && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$RUST_VERSION" \
        --target x86_64-unknown-linux-gnu --target x86_64-pc-windows-gnu --component clippy \
    && chmod -R a+rwX "$RUSTUP_HOME" "$CARGO_HOME"
# appimagetool (continuous build of the AppImage project); runs with
# --appimage-extract-and-run because containers have no FUSE.
RUN curl -sSfL -o /usr/local/bin/appimagetool \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage \
    && chmod +x /usr/local/bin/appimagetool
# The AppImage runtime appimagetool embeds (else it downloads one per build).
RUN curl -sSfL -o /usr/local/share/appimage-runtime-x86_64 \
        https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64
