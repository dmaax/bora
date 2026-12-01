# Runtime for the Prism Launcher 12.0.0 oracle (extracted AppImage mounted at /opt/prism).
FROM ubuntu:24.04
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      ca-certificates libfontconfig1 libglib2.0-0t64 libegl1 libgl1 libdbus-1-3 libxkbcommon0 \
 && rm -rf /var/lib/apt/lists/*
ENV LANG=C.UTF-8 QT_QPA_PLATFORM=offscreen
