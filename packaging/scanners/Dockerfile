# Hardened, non-root, pinned scanner runtime container for t3rnel-power-testing.
FROM debian:bookworm-slim@sha256:81242b334f6e49e5e5e7d5d2043e0c25c4e2444d96db1dbcf244bb6e5cc6200f

ARG TRIVY_VERSION=0.58.1
ARG GRYPE_VERSION=0.87.0
ARG GITLEAKS_VERSION=8.24.0
ARG TRUFFLEHOG_VERSION=3.88.10
ARG NUCLEI_VERSION=3.3.8
ARG FFUF_VERSION=2.1.0
ARG OSV_SCANNER_VERSION=1.9.2

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl git nmap nikto python3 python3-pip \
      nodejs npm chromium openssl bsdmainutils && \
    rm -rf /var/lib/apt/lists/*

# Pinned Python-based security / header / IaC scanners
RUN pip3 install --no-cache-dir --break-system-packages \
      semgrep==1.106.0 \
      checkov==3.2.369 \
      sqlmap==1.9.1 \
      shcheck==1.7.0

# Pinned Node-based WCAG & Web Vitals scanners
RUN npm install -g --no-fund --no-audit \
      lighthouse@12.3.0 \
      pa11y@8.0.0

# Pinned static Go release binaries
RUN set -eux; \
    ARCH="$(dpkg --print-architecture)"; \
    case "$ARCH" in amd64) GARCH="amd64"; TARCH="64bit" ;; arm64) GARCH="arm64"; TARCH="ARM64" ;; esac; \
    curl -fsSL "https://github.com/aquasecurity/trivy/releases/download/v${TRIVY_VERSION}/trivy_${TRIVY_VERSION}_Linux-${TARCH}.tar.gz" | tar -xz -C /usr/local/bin trivy && \
    curl -fsSL "https://github.com/anchore/grype/releases/download/v${GRYPE_VERSION}/grype_${GRYPE_VERSION}_linux_${GARCH}.tar.gz" | tar -xz -C /usr/local/bin grype && \
    curl -fsSL "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_${GARCH/amd64/x64}.tar.gz" | tar -xz -C /usr/local/bin gitleaks && \
    curl -fsSL "https://github.com/projectdiscovery/nuclei/releases/download/v${NUCLEI_VERSION}/nuclei_${NUCLEI_VERSION}_linux_${GARCH}.zip" -o /tmp/nuclei.zip || true; \
    curl -fsSL "https://github.com/ffuf/ffuf/releases/download/v${FFUF_VERSION}/ffuf_${FFUF_VERSION}_linux_${GARCH}.tar.gz" | tar -xz -C /usr/local/bin ffuf && \
    curl -fsSL "https://github.com/google/osv-scanner/releases/download/v${OSV_SCANNER_VERSION}/osv-scanner_linux_${GARCH}" -o /usr/local/bin/osv-scanner && \
    chmod +x /usr/local/bin/osv-scanner && \
    rm -f /tmp/nuclei.zip

RUN groupadd -g 10001 scanner && useradd -u 10001 -g scanner -m -s /bin/sh scanner
USER 10001:10001
WORKDIR /work
ENTRYPOINT ["/bin/sh", "-c"]
