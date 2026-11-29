FROM mcr.microsoft.com/playwright:v1.52.0-noble

WORKDIR /app

COPY package.json ./
RUN npm install --omit=dev

COPY src ./src

ENV NODE_ENV=production
ENV WORKER_PROFILE_DIR=/app/profile

VOLUME ["/app/profile"]

ENTRYPOINT ["node", "src/index.mjs"]
