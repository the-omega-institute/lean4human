FROM rust:1.97.0-slim-trixie@sha256:686a437ead83701e8f871e66e838c3ec55f46b5fc235b025756396ac823bdc51 AS build
RUN apt-get update && apt-get install -y --no-install-recommends fonts-dejavu-core fonts-dejavu-mono fonts-wqy-microhei \
    && mkdir -p /app/fonts \
    && cp /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf \
          /usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf \
          /usr/share/fonts/truetype/wqy/wqy-microhei.ttc /app/fonts/ \
    && test -s /app/fonts/DejaVuSans.ttf \
    && test -s /app/fonts/DejaVuSansMono.ttf \
    && test -s /app/fonts/wqy-microhei.ttc \
    && cp /usr/share/doc/fonts-dejavu-core/copyright /app/fonts/DejaVu-license.txt \
    && cp /usr/share/doc/fonts-wqy-microhei/copyright /app/fonts/WenQuanYi-license.txt \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build/api
COPY locales.json ../
COPY api/Cargo.toml api/Cargo.lock ./
COPY api/config/app.toml ./config/
COPY api/src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/api/target \
    cargo build --release --locked && cp target/release/chrono-app-api /out-api

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:cc66d222f0a7ec996b78a99fe76a969bc80b539a5016ad866c14d1949bc6d0ab
ENV PORT=8080 APP_CONFIG_PATH=/app/app.config.json OG_FONT_DIR=/app/fonts
WORKDIR /app
COPY api/config/app.toml ./config/
COPY app.config.json ./
COPY --from=build /app/fonts/ /app/fonts/
COPY --from=build /out-api /usr/local/bin/chrono-app-api
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/chrono-app-api"]
