# YourTURN command-line server as a container image.
#
# Built from the static executables of the release workflow
# (dist/yourturn-linux-amd64, -arm64, -armv7), so the image holds nothing
# but the program: no shell, no system libraries.
#
#   docker run -d --name yourturn --restart unless-stopped --network host \
#     -v yourturn:/data ghcr.io/iprodev/yourturn
#
# Settings: environment variables (YOURTURN_PASSWORD, YOURTURN_PUBLIC_IP, ...)
# or /data/yourturn.toml, which is created on the first start.
FROM scratch
ARG TARGETARCH
ARG TARGETVARIANT
LABEL org.opencontainers.image.title="YourTURN" \
      org.opencontainers.image.description="A standalone, zero-setup WebRTC TURN/STUN server" \
      org.opencontainers.image.source="https://github.com/iprodev/YourTURN" \
      org.opencontainers.image.licenses="MIT"
COPY --chmod=755 dist/yourturn-linux-${TARGETARCH}${TARGETVARIANT} /yourturn
# A directory the unprivileged user owns, for the settings file.
COPY --chown=65534:65534 packaging/docker/data /data
ENV YOURTURN_CONFIG=/data/yourturn.toml
VOLUME /data
USER 65534:65534
EXPOSE 3478/udp 3478/tcp 5349/tcp
ENTRYPOINT ["/yourturn"]
CMD ["start"]
