FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09 AS gateway
RUN apt-get update -qq && apt-get install -y --no-install-recommends \
    python3-aiohttp python3-pyotp nodejs python3-seccomp git openssh-client curl ca-certificates libgomp1 libstdc++6 \
    && groupadd -g 10001 jarvis && useradd -u 10001 -g jarvis -M -s /usr/sbin/nologin jarvis \
    && rm -rf /var/lib/apt/lists/* && install -d -o 10001 -g 10001 -m 0700 /data/private /run/stdio /run/project /run/browser /project
COPY --chown=10001:10001 web /opt/web

FROM gateway
COPY --chmod=0555 jarvis /usr/local/bin/jarvis
COPY --chown=10001:10001 speech /opt/speech
USER 10001:10001
ENTRYPOINT ["/usr/bin/python3", "-I", "/opt/web/server.py", "--binary", "/usr/local/bin/jarvis", "--state", "/data/private", "--container"]
