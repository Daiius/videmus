# 通しの確認（WHIP の配信 → 視聴）

ブラウザ 1 つで、WHIP の配信（Chromium の映像・音声。映像は H264 を優先）と、視聴（mediasoup-client。
next の `src/lib/webRtcClient.ts` と同じ手順）を行い、受けた映像のフレーム数などを表示する。
resource-server と DB は使わず、media-server の HTTP を直接叩く。OBS との相性はここでは確かめられない。

```sh
# 準備（この e2e/ の中で。依存はコミットしない）
npm i --no-save mediasoup-client@3.26.0 esbuild@0.25
npx esbuild client.js --bundle --format=iife --outfile=bundle.js

# media-server を起動する（Rust 版の例。Node 版のイメージでも同じ API で試せる）
PORT=14005 ANNOUNCED_IP=127.0.0.1 WEBRTC_PORT=44400 cargo run   # media-server-rs/ で

# ページを配り、/api/* を media-server に中継する（ブラウザから同じオリジンで叩くため）
node server.mjs 18080 http://127.0.0.1:14005
```

ブラウザで `http://127.0.0.1:18080/` を開き、「通しで試す」を押す。`view_video.framesDecoded` が増えていて、
`log` の各ステップが 200 / 201 なら通っている。
