# t3pt-runner with the scanners it uses. Built by the release workflow from the released programs:
#   docker build -f packaging/runner/Dockerfile <folder holding amd64/t3pt-runner and arm64/t3pt-runner>
FROM python:3.13-slim-bookworm@sha256:e7eb637a371cde6969075753238611dfda78dc9eeea4b5790708ebf4f1addee7
ARG TARGETARCH
ARG SEMGREP_VERSION=1.190.0
ARG TRIVY_VERSION=0.77.0
ARG GITLEAKS_VERSION=8.30.1

RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl git openssh-client; \
    rm -rf /var/lib/apt/lists/*; \
    pip install --no-cache-dir "semgrep==${SEMGREP_VERSION}"; \
    case "$TARGETARCH" in \
      amd64) trivy=64bit gitleaks=x64 \
        trivy_sum=c9504e6ff8184b91e8e7266c84ad8538f76347f1e5488e07cb083855883cd9a6 \
        gitleaks_sum=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb ;; \
      arm64) trivy=ARM64 gitleaks=arm64 \
        trivy_sum=fd74c0251b136a68532f1cdbe38c3a52c2da1b4f11b0b81f643babfbc36ca595 \
        gitleaks_sum=e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080 ;; \
      *) echo "no scanners for $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 -o /tmp/trivy.tgz "https://github.com/aquasecurity/trivy/releases/download/v${TRIVY_VERSION}/trivy_${TRIVY_VERSION}_Linux-${trivy}.tar.gz"; \
    curl -fsSL --retry 3 -o /tmp/gitleaks.tgz "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_${gitleaks}.tar.gz"; \
    printf '%s  %s\n' "$trivy_sum" /tmp/trivy.tgz "$gitleaks_sum" /tmp/gitleaks.tgz | sha256sum -c -; \
    tar -xzf /tmp/trivy.tgz -C /usr/local/bin trivy; \
    tar -xzf /tmp/gitleaks.tgz -C /usr/local/bin gitleaks; \
    rm /tmp/*.tgz; \
    git config --system --add safe.directory '*'; \
    useradd --uid 10001 --create-home runner; \
    install -d -o runner -g runner /home/runner/.t3pt

COPY ${TARGETARCH}/t3pt-runner /usr/local/bin/t3pt-runner
USER 10001:10001
# The vulnerability database is kept with the runner's own files, so a new container does not download it again.
ENV HOME=/home/runner TRIVY_CACHE_DIR=/home/runner/.t3pt/trivy
WORKDIR /home/runner
RUN t3pt-runner --version && semgrep --version && trivy --version && gitleaks version
ENTRYPOINT ["t3pt-runner"]
