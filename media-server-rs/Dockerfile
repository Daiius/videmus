# media-server の Rust 版（試作）のイメージ。手元の compose で Node 版と差し替えて試すためのもの
# （docker-compose.rs.yml）。本番の workflow（build-push-images.yml）はまだこれを作らない。
#
# mediasoup の crate は C++ の worker をソースからビルドし、このバイナリに静的にリンクする
# （Node 版のような prebuilt の mediasoup-worker の取得は要らない）。そのビルドに Python と pip を、
# 生成する Rust のコード（flatbuffers）の整形に rustfmt を使う。
# ビルドの手順は、ソースの変更で worker を作り直さないように、cargo のキャッシュをマウントする。

FROM rust:1-trixie AS build

RUN apt-get update \
    && apt-get install -y --no-install-recommends python3-pip python3-venv \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add rustfmt

WORKDIR /workspace/media-server-rs
COPY media-server-rs/Cargo.toml media-server-rs/Cargo.lock ./
COPY media-server-rs/src/ ./src/

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/workspace/media-server-rs/target \
    cargo build --release --locked \
    && cp target/release/videmus-media-server /videmus-media-server


# libstdc++ は静的にリンクされるので、glibc と libgcc がある cc で足りる
FROM gcr.io/distroless/cc-debian13

COPY --from=build /videmus-media-server /videmus-media-server

# ビルドの版（prd/05 §4）。`GET /version` が返す。Node 版の Dockerfile と同じ渡し方
ARG GIT_COMMIT=unknown
ARG BUILD_TIME=unknown
ARG GIT_DIRTY=false
ENV GIT_COMMIT=$GIT_COMMIT BUILD_TIME=$BUILD_TIME GIT_DIRTY=$GIT_DIRTY

ENTRYPOINT ["/videmus-media-server"]
