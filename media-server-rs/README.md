# media-server-rs（試作）

media-server の Rust 版。Node 版（[`../media-server`](../media-server)）と同じ HTTP の API を持ち、
resource-server は変えずに向け先だけ差し替えて使えるようにする。
mediasoup は [Rust の crate](https://crates.io/crates/mediasoup) を使う。C++ の worker は同じもので、
Node 版のような子プロセスではなく、このプロセスの中のスレッドとして動く。

**本番には出ていない。** 本番のイメージの workflow（`build-push-images.yml`）は、このディレクトリを見ない。
本番を切り替えるときは、`videmus-media-server` のイメージの中身をこちらに差し替える（イメージ名は変えない）。

## 移した範囲

| ルート | 状態 |
|---|---|
| `POST /whip/:id` | **未移植**（501 を返す）。SDP の offer から answer を作る処理（Node 版は mediasoup-client の `ortc` と `RemoteSdp` を借りている）を自前で書く必要がある |
| `DELETE /whip/test-broadcast/:id` | 移植済み |
| `GET /streaming-status/:channelId` | 移植済み |
| `GET /mediasoup/router-rtp-capabilities/:id` | 移植済み |
| `GET /mediasoup/streamer-transport-parameters/:id` | 移植済み |
| `POST /mediasoup/client-connect/:streamId/:transportId` | 移植済み |
| `POST /mediasoup/consumer-parameters/:streamId/:transportId` | 移植済み |
| `POST /mediasoup/resume-consumer/:streamId/:transportId` | 移植済み |
| `GET /internal/viewer-count/:broadcastId` | 移植済み |
| `POST /internal/update-stream-id/:broadcastId` | 移植済み |
| `GET /version` | 移植済み |

WHIP が無いと配信のリソース（Router）が作られないので、視聴の側のルートは、まだ実際の配信では確かめていない。

## Node 版との違い

- 配信のエントリを取り除くと、Router と配下の transport・producer・consumer が全部閉じる
  （Rust の mediasoup のオブジェクトは、最後の参照が drop されたときに閉じる）。Node 版の配信の停止は、Router を閉じずに残していた。
  視聴者の ICE が disconnected になったときも同じで、Node 版は consumer だけを閉じ、transport は残していた
- 停止の手順（[prd/02](../prd/02-architecture.md) §3.2）は Node 版と同じ（[`src/shutdown.rs`](./src/shutdown.rs)）。
  違うのは時間の配分だけで、処理中を待つ上限 7.5 秒のあと、受け付けを止めてから接続が閉じ切るのを 0.5 秒まで待つ
  （Node 版は closer 0.5 秒とログの書き出し 0.5 秒）
- 本文の JSON が読めないときの応答: `client-connect` / `consumer-parameters` は 500（Node 版と同じ）、
  `update-stream-id` は 400（本文の形は Node 版の zod の応答と違う）
- ログは `RUST_LOG`（既定は `info`）。Node 版の `DEBUG` は読まない

## 開発

```sh
# 手元で（Rust と Python の pip が要る。初回は C++ の worker のビルドで数分かかる）
cargo test

# 開発環境の media-server を Rust 版に差し替えて起動する（サービス名・ポート・環境変数は Node 版と同じ）
docker compose -f docker-compose.yml -f docker-compose.rs.yml up --build --watch
```

イメージは [`Dockerfile`](./Dockerfile)。読み込むファイルは
[`Dockerfile.dockerignore`](./Dockerfile.dockerignore) で絞っている（ルートの `.dockerignore` を変えると、
本番のイメージの workflow の対象に当たり、Node 版の media-server が作り直されて本番で入れ替わるため）。
