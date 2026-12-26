# The t3pt server, worker, tools and console, with a browser for testing websites. Built from the released programs:
#   docker build -f packaging/docker/Dockerfile <folder holding amd64/{bin,console}, arm64/{bin,console} and mcp-server-playwright>
FROM node:22-bookworm-slim
ARG TARGETARCH
# The version the engine is written against: PLAYWRIGHT_MCP_PKG in the drivers crate.
ARG PLAYWRIGHT_MCP_VERSION=0.0.28
ENV PLAYWRIGHT_BROWSERS_PATH=/opt/playwright/browsers
RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates git; \
    npm install --prefix /opt/playwright --omit=dev --no-audit --no-fund "@playwright/mcp@${PLAYWRIGHT_MCP_VERSION}"; \
    node /opt/playwright/node_modules/playwright/cli.js install --with-deps --no-shell chromium; \
    rm -rf /var/lib/apt/lists/* /root/.npm; \
    groupadd --gid 10001 t3pt; \
    useradd --uid 10001 --gid 10001 --home-dir /var/lib/t3pt --create-home t3pt; \
    install -d -o t3pt -g t3pt /var/lib/t3pt/artefacts
COPY mcp-server-playwright /usr/local/bin/mcp-server-playwright
COPY ${TARGETARCH}/bin/ /usr/local/bin/
COPY ${TARGETARCH}/console/ /usr/share/t3pt/console/
USER 10001:10001
ENV HOME=/var/lib/t3pt \
    T3PT_HOME=/var/lib/t3pt \
    T3PT_ARTEFACT_DIR=/var/lib/t3pt/artefacts \
    T3PT_CONSOLE_DIR=/usr/share/t3pt/console \
    T3PT_BROWSER_DRIVER=playwright-mcp \
    T3PT_BIND=0.0.0.0:8080
WORKDIR /var/lib/t3pt
VOLUME /var/lib/t3pt
EXPOSE 8080
RUN t3pt --version && mcp-server-playwright --version
ENTRYPOINT ["/usr/local/bin/t3pt-server"]
