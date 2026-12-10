FROM node:24-alpine AS build
WORKDIR /app/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY locales.json /app/locales.json
COPY web/ ./
ARG SOURCE_REPOSITORY
RUN npm run build

FROM node:24-alpine
WORKDIR /app
COPY --from=build /app/web/dist/ ./dist/
COPY web/server.mjs ./server.mjs
USER 101:101
EXPOSE 8080
ENTRYPOINT ["node", "/app/server.mjs"]
