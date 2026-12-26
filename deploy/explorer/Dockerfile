FROM node:24-trixie-slim
WORKDIR /app
COPY deploy/explorer/package*.json ./
RUN npm ci --omit=dev --ignore-scripts
COPY src/serve/explorer.html index.html
COPY src/serve/explorer.css app.css
COPY src/serve/graph.js src/serve/explorer.js src/serve/identities.js ./
COPY deploy/explorer/*.mjs deploy/explorer/admin.html ./
RUN node build.mjs
USER node
CMD ["node","server.mjs"]
