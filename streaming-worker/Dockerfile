FROM mcr.microsoft.com/playwright:v1.52.0-noble

# 安装官方 Google Chrome（原生自带 amd64/arm64 Widevine CDM，解决 Netflix M7701-1003）与 Xvfb
RUN set -eux; \
    ARCH="$(dpkg --print-architecture)"; \
    curl -fsSL -o /tmp/google-chrome.deb "https://dl.google.com/linux/direct/google-chrome-stable_current_${ARCH}.deb"; \
    apt-get update; \
    apt-get install -y --no-install-recommends /tmp/google-chrome.deb xvfb; \
    rm -f /tmp/google-chrome.deb; \
    rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY package.json ./
RUN npm install --omit=dev

COPY src ./src

ENV NODE_ENV=production
ENV WORKER_PROFILE_DIR=/app/profile
ENV CHROME_EXECUTABLE_PATH=/usr/bin/google-chrome

VOLUME ["/app/profile"]

ENTRYPOINT ["xvfb-run", "--auto-servernum", "--server-args=-screen 0 1280x720x24", "node", "src/index.mjs"]
