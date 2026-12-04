// WHIP の SDP の処理の「正解」を、Node 版と同じライブラリ（mediasoup-client 3.26.0 と sdp-transform 2.15.0）で作る。
// Rust 版のテスト（src/whip/mod.rs の matches_node_golden。`cargo test` で回る）は、ここで書き出したファイルと突き合わせる。
//
// 手順は media-server/src/lib/postWhip.ts と同じ。mediasoup の呼び出し（Router・Transport の作成、connect、produce）は、
// 決まった値（router-rtp-capabilities.json・transport.json）で置き換える。postWhip.ts を直したら、ここも直す。
//
// 作り直し方（リポジトリの根で。Node の依存は手元に置かないので、使い捨てのコンテナで動かす）:
//   docker run --rm -v "$PWD/media-server-rs/tests/whip:/w" -w /tmp node:24-trixie-slim \
//     sh -c 'npm i --silent mediasoup-client@3.26.0 sdp-transform@2.15.0 && node /w/generate.mjs /w'
// 書き出すもの（offer の <名前>.sdp ごと）:
//   <名前>.answer.sdp   answer の SDP
//   <名前>.produce.json producer に渡す RTP のパラメータ（[{ kind, rtpParameters }]）と、connect に渡す DTLS のパラメータ
//   <名前>.error.txt    途中で失敗したとき（Node 版は 500 を返す）のメッセージ
import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'

// ライブラリは、作業ディレクトリ（npm i した場所）から読む
const require = createRequire(path.join(process.cwd(), 'noop.js'))
const sdpTransform = require('sdp-transform')
const ortc = require('mediasoup-client/ortc')
const sdpCommonUtils = require('mediasoup-client/handlers/sdp/commonUtils')
const sdpUnifiedPlanUtils = require('mediasoup-client/handlers/sdp/unifiedPlanUtils')
const { RemoteSdp } = require('mediasoup-client/handlers/sdp/RemoteSdp')

const dir = process.argv[2]
const read = (name) => JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'))
const transport = read('transport.json')
// ICE のパスワードは、秘密情報の検査に掛からないようにファイルに置かず、usernameFragment と同じ値にする（Rust 版のテストも同じ）
transport.iceParameters.password = transport.iceParameters.usernameFragment

for (const file of fs.readdirSync(dir).filter((f) => f.endsWith('.sdp') && !f.endsWith('.answer.sdp')).sort()) {
  const name = file.slice(0, -'.sdp'.length)
  for (const out of ['.answer.sdp', '.produce.json', '.error.txt']) fs.rmSync(path.join(dir, name + out), { force: true })
  // Router の RTP の能力は、Node 版の mediasoup と同じく呼び出しのたびに複製を渡す
  const routerRtpCapabilities = read('router-rtp-capabilities.json')
  try {
    const sdpOffer = fs.readFileSync(path.join(dir, file), 'utf8')
    const localSdpObject = sdpTransform.parse(sdpOffer)
    const rtpCapabilities = sdpCommonUtils.extractRtpCapabilities({ sdpObject: localSdpObject })
    const dtlsParameters = sdpCommonUtils.extractDtlsParameters({ sdpObject: localSdpObject })
    const extendedRtpCapabilities = ortc.getExtendedRtpCapabilities(rtpCapabilities, routerRtpCapabilities, true)
    const sendingRtpParametersByKind = {
      audio: ortc.getSendingRtpParameters('audio', extendedRtpCapabilities),
      video: ortc.getSendingRtpParameters('video', extendedRtpCapabilities),
    }
    const sendingRemoteRtpParametersByKind = {
      audio: ortc.getSendingRemoteRtpParameters('audio', extendedRtpCapabilities),
      video: ortc.getSendingRemoteRtpParameters('video', extendedRtpCapabilities),
    }
    const remoteSdp = new RemoteSdp({
      iceParameters: transport.iceParameters,
      iceCandidates: transport.iceCandidates,
      dtlsParameters: { ...transport.dtlsParameters, role: 'client' },
      sctpParameters: undefined,
    })
    const produced = []
    for (const { type, mid } of localSdpObject.media) {
      const mediaSectionIdx = remoteSdp.getNextMediaSectionIdx()
      const offerMediaObject = localSdpObject.media[mediaSectionIdx.idx]
      const sendingRtpParameters = { ...sendingRtpParametersByKind[type] }
      const sendingRemoteRtpParameters = { ...sendingRemoteRtpParametersByKind[type] }
      sendingRtpParameters.mid = mid.toString()
      sendingRtpParameters.rtcp.cname = sdpCommonUtils.getCname({ offerMediaObject })
      sendingRtpParameters.encodings = sdpUnifiedPlanUtils.getRtpEncodings({
        offerMediaObject,
        codecs: sendingRtpParameters.codecs,
      })
      remoteSdp.send({
        offerMediaObject,
        reuseMid: mediaSectionIdx.reuseMid,
        offerRtpParameters: sendingRtpParameters,
        answerRtpParameters: sendingRemoteRtpParameters,
        codecOptions: {},
      })
      // produce の代わり。mediasoup は codecs が空の RTP のパラメータを受け付けない
      if (sendingRtpParameters.codecs.length === 0) throw new Error(`no codecs for ${type}`)
      produced.push({ kind: type, rtpParameters: JSON.parse(JSON.stringify(sendingRtpParameters)) })
    }
    fs.writeFileSync(path.join(dir, `${name}.answer.sdp`), remoteSdp.getSdp())
    fs.writeFileSync(
      path.join(dir, `${name}.produce.json`),
      JSON.stringify({ dtlsParameters, producers: produced }, null, 2) + '\n',
    )
    console.log(`${name}: ok`)
  } catch (err) {
    fs.writeFileSync(path.join(dir, `${name}.error.txt`), `${err}\n`)
    console.log(`${name}: error: ${err}`)
  }
}
