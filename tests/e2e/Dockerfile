# Real-game end-to-end runtime: Java 21, Xvfb, software OpenGL (Mesa llvmpipe).
FROM ubuntu:24.04
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      ca-certificates openjdk-21-jre xvfb libgl1-mesa-dri libglx-mesa0 libegl1 \
      libx11-6 libxrandr2 libxcursor1 libxi6 libxinerama1 libxxf86vm1 libxext6 libxtst6 procps x11-apps imagemagick \
 && rm -rf /var/lib/apt/lists/*
ENV LANG=C.UTF-8
