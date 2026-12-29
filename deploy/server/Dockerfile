FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09

# Docker copies this private parent into an empty named volume on first mount.
RUN install -d -o 10001 -g 10001 -m 0700 /data/private
COPY --chmod=0555 jarvis /usr/local/bin/jarvis
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/jarvis"]
