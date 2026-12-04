# media-server-rs（試作）

media-server の Rust 版。Node 版（[`../media-server`](../media-server)）と同じ HTTP の API を持ち、
resource-server は変えずに向け先だけ差し替えて使えるようにする。
mediasoup は [Rust の crate](https://crates.io/crates/mediasoup) を使う。C++ の worker は同じもので、
Node 版のような子プロセスではなく、このプロセスの中のスレッドとして動く。

**本番には出ていない。** 本番のイメージの workflow（`build-push-images.yml`）は、このディレクトリを見ない。
本番を切り替えるときは、`videmus-media-server` のイメージの中身をこちらに差し替える（イメージ名は変えない）。

## 移した範囲

Node 版のルートは全部移した（パス・ステータス・本文の形は Node 版と同じ）。

`POST /whip/:id` の SDP の処理（offer の読み取り、Router の能力との突き合わせ、answer の組み立て）は、
Node 版が借りている mediasoup-client 3.26.0 と sdp-transform の処理を [`src/whip/`](./src/whip) に写したもの。
Node 版と同じ結果になることを、次の 2 つで確かめる:

- **正解との突き合わせ**（`cargo test`）: [`tests/whip/`](./tests/whip) の offer ごとに、Node 版のライブラリで作った
  answer の SDP と producer の RTP のパラメータ（[`generate.mjs`](./tests/whip/generate.mjs) が書き出す）と、文字単位で比べる。
  offer を足したとき・`media-server/src/lib/postWhip.ts` を直したときは、`generate.mjs` の先頭の手順で正解を作り直す
- **通しの確認**（[`e2e/`](./e2e)）: ブラウザから WHIP で配信し、mediasoup-client で視聴する

## Node 版との違い

- WHIP の受信: Node 版は最初に配信のエントリを登録し、途中で失敗してもエントリを残す（視聴の側から「配信中」に見える）。
  こちらは Router・Transport・Producer が全部できてから登録し、失敗したら何も残さない。answer の `o=` 行の名前は
  `videmus-media-server`（Node 版は `mediasoup-client-v3.26.0`）。応答の Content-Type（`text/plain; charset=UTF-8`）は Node 版と同じ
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
