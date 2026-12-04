// 静的ファイルと、/api/* を media-server に中継する（ブラウザから同じオリジンで叩くため）
import http from 'node:http'
import fs from 'node:fs'
const [port, media] = [Number(process.argv[2]), process.argv[3]]
http.createServer(async (req, res) => {
  if (req.url.startsWith('/api/')) {
    const body = await new Promise(r => { const c = []; req.on('data', d => c.push(d)); req.on('end', () => r(Buffer.concat(c))) })
    const headers = { ...req.headers }; delete headers.host; delete headers['content-length']
    const r = await fetch(media + req.url.slice(4), { method: req.method, headers, body: ['GET', 'HEAD'].includes(req.method) ? undefined : body })
    const h = {}; r.headers.forEach((v, k) => { if (k !== 'content-encoding' && k !== 'content-length' && k !== 'transfer-encoding') h[k] = v })
    res.writeHead(r.status, h); res.end(Buffer.from(await r.arrayBuffer())); return
  }
  const f = req.url === '/bundle.js' ? 'bundle.js' : 'index.html'
  res.writeHead(200, { 'content-type': f.endsWith('.js') ? 'text/javascript' : 'text/html' }); res.end(fs.readFileSync(f))
}).listen(port, () => console.log(`e2e page on ${port} -> ${media}`))
