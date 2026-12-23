# An older glibc than the desktop's, so the AppImage runs on more distributions.
FROM rust:1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends clang lld llvm libfontconfig-dev libwebkit2gtk-4.1-dev pkg-config && rm -rf /var/lib/apt/lists/*
