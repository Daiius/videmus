// 通しの確認用: 配信（WHIP）と視聴（mediasoup-client、next の webRtcClient.ts と同じ手順）
import { Device } from 'mediasoup-client'

const api = (p, init) => fetch(`/api${p}`, init)
const log = (...a) => { window.__log.push(a.join(' ')); console.log(...a) }
window.__log = []

window.publish = async (broadcastId, channelId, preferH264) => {
  const canvas = document.createElement('canvas'); canvas.width = 640; canvas.height = 360
  const ctx = canvas.getContext('2d'); let n = 0
  setInterval(() => { ctx.fillStyle = `hsl(${(n++ * 7) % 360} 80% 50%)`; ctx.fillRect(0, 0, 640, 360); ctx.fillStyle = '#fff'; ctx.fillText(String(n), 20, 40) }, 33)
  const video = canvas.captureStream(30).getVideoTracks()[0]
  const ac = new AudioContext(); const osc = ac.createOscillator(); const dst = ac.createMediaStreamDestination(); osc.connect(dst); osc.start()
  const audio = dst.stream.getAudioTracks()[0]
  const stream = new MediaStream([audio, video])
  const pc = new RTCPeerConnection()
  pc.addTransceiver(audio, { direction: 'sendonly', streams: [stream] })
  const vt = pc.addTransceiver(video, { direction: 'sendonly', streams: [stream] })
  if (preferH264) {
    const codecs = RTCRtpSender.getCapabilities('video').codecs
    vt.setCodecPreferences([...codecs.filter(c => /h264/i.test(c.mimeType)), ...codecs.filter(c => !/h264/i.test(c.mimeType))])
  }
  await pc.setLocalDescription(await pc.createOffer())
  const res = await api(`/whip/${broadcastId}`, { method: 'POST', headers: { 'Content-Type': 'application/sdp', 'X-Current-Channel-Id': channelId }, body: pc.localDescription.sdp })
  const answer = await res.text()
  log('WHIP', res.status, res.headers.get('content-type'), res.headers.get('location'))
  if (res.status !== 201) throw new Error(`WHIP ${res.status}: ${answer}`)
  await pc.setRemoteDescription({ type: 'answer', sdp: answer })
  window.__pub = pc
  return res.status
}

window.view = async (streamId) => {
  const caps = await (await api(`/mediasoup/router-rtp-capabilities/${streamId}`)).json()
  const device = new Device(); await device.load({ routerRtpCapabilities: caps })
  const tp = await (await api(`/mediasoup/streamer-transport-parameters/${streamId}`)).json()
  const transport = device.createRecvTransport(tp)
  transport.on('connect', async ({ dtlsParameters }, cb, eb) => {
    try {
      const r = await api(`/mediasoup/client-connect/${streamId}/${tp.id}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(dtlsParameters) })
      log('client-connect', r.status); cb()
    } catch (e) { eb(e) }
  })
  transport.on('connectionstatechange', s => log('viewer transport', s))
  const cr = await api(`/mediasoup/consumer-parameters/${streamId}/${tp.id}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(device.rtpCapabilities) })
  const params = await cr.json()
  log('consumer-parameters', cr.status, params.map(p => `${p.kind}:${p.rtpParameters.codecs[0].mimeType}`).join(','))
  const consumers = []
  for (const p of params) consumers.push(await transport.consume(p))
  const rr = await api(`/mediasoup/resume-consumer/${streamId}/${tp.id}`, { method: 'POST' })
  log('resume-consumer', rr.status)
  const el = document.createElement('video'); el.muted = true; el.autoplay = true; el.playsInline = true
  el.srcObject = new MediaStream(consumers.map(c => c.track)); document.body.appendChild(el)
  window.__viewer = { transport, consumers, el }
  return params.length
}

window.report = async () => {
  const out = {}
  const pub = await window.__pub.getStats()
  pub.forEach(r => { if (r.type === 'outbound-rtp') out[`pub_${r.kind}`] = { bytesSent: r.bytesSent, codec: pub.get(r.codecId)?.mimeType } })
  out.pub_state = window.__pub.connectionState
  for (const c of window.__viewer.consumers) {
    const s = await c.getStats()
    s.forEach(r => { if (r.type === 'inbound-rtp') out[`view_${r.kind}`] = { bytesReceived: r.bytesReceived, packetsLost: r.packetsLost, framesDecoded: r.framesDecoded, nackCount: r.nackCount, codec: s.get(r.codecId)?.mimeType } })
  }
  out.view_size = `${window.__viewer.el.videoWidth}x${window.__viewer.el.videoHeight}`
  out.log = window.__log
  return out
}

// ボタンから通しで試す: 配信 → 3 秒待つ → 視聴 → 8 秒待つ → 結果を表示
window.runAll = async () => {
  const out = document.getElementById('out')
  out.textContent = '実行中…'
  try {
    await window.publish('e2e-broadcast', 'e2e-channel', true)
    await new Promise(r => setTimeout(r, 3000))
    await window.view('e2e-channel')
    await new Promise(r => setTimeout(r, 8000))
    out.textContent = JSON.stringify(await window.report(), null, 2)
  } catch (e) {
    out.textContent = `失敗: ${e}\n${window.__log.join('\n')}`
  }
}
