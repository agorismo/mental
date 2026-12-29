# ───────────────────────── Etapa 1: compilar a interface (WASM) ─────────────────────────
FROM rust:1.83-bookworm AS web
RUN rustup target add wasm32-unknown-unknown \
 && cargo install --locked trunk wasm-bindgen-cli
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
WORKDIR /src/crates/web
RUN trunk build --release

# ───────────────────────── Etapa 2: compilar o servidor ─────────────────────────
FROM rust:1.83-bookworm AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p mental-server

# ───────────────────────── Etapa 3: imagem final enxuta ─────────────────────────
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /app mental
WORKDIR /app
COPY --from=server /src/target/release/mental-server /usr/local/bin/mental-server
COPY --from=web    /src/crates/web/dist /app/web

ENV MENTAL_BIND=0.0.0.0:7700 \
    MENTAL_MEDIA_PORT=7701 \
    MENTAL_DATA_DIR=/app/data \
    MENTAL_WEB_DIR=/app/web

# HTTP(S) e a porta UDP de mídia (voz/vídeo).
EXPOSE 7700/tcp 7701/udp
VOLUME ["/app/data"]
USER mental

# Para acesso de fora da máquina, passe o IP público:
#   docker run -e MENTAL_PUBLIC_IP=SEU_IP -p 7700:7700 -p 7701:7701/udp ...
ENTRYPOINT ["mental-server"]
