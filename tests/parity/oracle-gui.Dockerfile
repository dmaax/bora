# Runtime for GUI-driven oracle scenarios: Prism 12.0.0 (extracted AppImage
# mounted at /opt/prism) on Xvfb with its xcb platform, driven by xdotool.
FROM ubuntu:24.04
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      ca-certificates libfontconfig1 libglib2.0-0t64 libegl1 libgl1 libdbus-1-3 libxkbcommon0 \
      xvfb xdotool xclip x11-utils imagemagick python3 fonts-dejavu-core libxkbcommon-x11-0 \
      libxcb-cursor0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 \
      libxcb-shape0 libxcb-xinerama0 libxcb-xkb1 libxcb-shm0 libxcb-sync1 libxcb-xfixes0 libx11-xcb1 \
 && rm -rf /var/lib/apt/lists/*
ENV LANG=C.UTF-8 QT_QPA_PLATFORM=xcb DISPLAY=:99
