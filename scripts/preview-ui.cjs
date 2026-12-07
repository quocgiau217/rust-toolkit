/* Preview saved UI without rebuilding embedded assets. Requires Node.js 18+.
 * Run a backend separately, then: node scripts/preview-ui.cjs [backend URL]
 * Only three known UI assets are served; other requests proxy to the backend.
 * Binds loopback only. This is a development helper, not a production server. */
'use strict';

const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');

const backend = new URL(process.argv[2] || 'http://127.0.0.1:3000');
if (backend.protocol !== 'http:' || !['127.0.0.1', 'localhost', '[::1]'].includes(backend.hostname)) {
  throw new Error('The preview backend must be a local HTTP server.');
}
const assets = {
  '/': ['index.html', 'text/html; charset=utf-8'],
  '/style.css': ['style.css', 'text/css; charset=utf-8'],
  '/app.js': ['app.js', 'text/javascript; charset=utf-8']
};
const uiRoot = path.resolve(__dirname, '../crates/webserver/ui');
const server = http.createServer((request, response) => {
  const asset = assets[new URL(request.url, 'http://localhost').pathname];
  if (asset && (request.method === 'GET' || request.method === 'HEAD')) {
    response.writeHead(200, { 'content-type': asset[1], 'cache-control': 'no-store' });
    if (request.method === 'HEAD') return response.end();
    const stream = fs.createReadStream(path.join(uiRoot, asset[0]));
    stream.on('error', () => response.destroy());
    stream.pipe(response);
    return;
  }
  // Keep the destination origin fixed, even for unusual incoming request URLs.
  const incoming = new URL(request.url, 'http://localhost');
  const upstream = http.request({
    hostname: backend.hostname, port: backend.port || 80,
    path: incoming.pathname + incoming.search, method: request.method,
    // The browser talks to this loopback preview, which then forwards the
    // request to the configured loopback backend. Present the backend origin
    // upstream so its same-origin guard can distinguish this dev proxy from
    // an actual cross-site request.
    headers: { ...request.headers, host: backend.host, origin: backend.origin }
  }, (result) => {
    response.writeHead(result.statusCode, result.headers);
    result.on('error', () => response.destroy());
    result.pipe(response);
  });
  upstream.on('error', () => {
    if (response.headersSent) return response.destroy();
    response.writeHead(502, { 'content-type': 'application/json; charset=utf-8' });
    response.end(JSON.stringify({ error: 'Không kết nối được backend. Hãy chạy webserver trước.' }));
  });
  request.on('aborted', () => upstream.destroy());
  response.on('close', () => { if (!response.writableFinished) upstream.destroy(); });
  request.pipe(upstream);
});
server.on('error', (error) => { console.error(error.message); process.exitCode = 1; });
server.listen(Number(process.env.UI_PREVIEW_PORT || 4173), '127.0.0.1', () => {
  console.log(`UI preview: http://127.0.0.1:${server.address().port} → ${backend.origin}`);
});
