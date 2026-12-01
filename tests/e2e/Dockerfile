# Real-game end-to-end runtime: Java 21 + 17 + 8 (legacy), Xvfb, software OpenGL (Mesa llvmpipe).
FROM ubuntu:24.04
RUN apt-get update -qq \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      ca-certificates curl openjdk-21-jre openjdk-17-jre xvfb libgl1-mesa-dri libglx-mesa0 libegl1 \
      x11-xserver-utils \
      libx11-6 libxrandr2 libxcursor1 libxi6 libxinerama1 libxxf86vm1 libxext6 libxtst6 procps x11-apps imagemagick \
 && rm -rf /var/lib/apt/lists/*
# Temurin 8 JRE for legacy versions (Ubuntu 24.04 ships no OpenJDK 8).
RUN curl -sSfL https://api.adoptium.net/v3/binary/latest/8/ga/linux/x64/jre/hotspot/normal/eclipse \
      -o /tmp/j8.tgz \
 && mkdir -p /opt/java8 && tar -xzf /tmp/j8.tgz -C /opt/java8 --strip-components=1 \
 && rm /tmp/j8.tgz && /opt/java8/bin/java -version
ENV LANG=C.UTF-8
