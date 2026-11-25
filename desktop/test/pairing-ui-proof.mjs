#!/usr/bin/env node
// Headless real-browser acceptance for the shared Devices UI. No user profile or external account is used.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '../..');
const browserBin = process.argv[2] || '/usr/lib64/trivalent/trivalent';
const token = 'pairing-ui-test-token';
const expectedRequest = Buffer.from('{"pairing_version":1,"session_id":"22222222-2222-4222-8222-222222222222","ciphertext":"synthetic"}');
const offerJson = (sessionId, label, withOrigin) => ` { "pairing_version":1,"session_id":"${sessionId}","intent":"pair_bridge","expires_at":${Math.floor(Date.now() / 1000) + 300},"host_label":${JSON.stringify(label)}${withOrigin ? ',"provider_origin":"https://push.example.test"' : ''},"vapid_public_key":"public","server_public_key":"server" } `;
const firstSessionId = '11111111-1111-4111-8111-111111111111';
let expectedOffer = '';
let offer = { session_id: firstSessionId };
let currentOfferJson = '';
let exactReceipt = '{"pairing_version":1,"session_id":"11111111-1111-4111-8111-111111111111","intent":"pair_bridge","nonce":"AAECAwQFBgcICQoL","ciphertext":"authenticated-receipt"}';
const apiCalls = [];
let offerCount = 0;
let cancelled = false;
let importedSession;
const automaticSession = '33333333-3333-4333-8333-333333333333';
const offlineDevice = { mode: 'encrypted_v3', active: true, endpoint_origin: 'https://push.example.test' };
const automaticDevice = { mode: 'encrypted_v3', active: true, endpoint_origin: 'https://new.example.test' };
let receivedRequest;

const status = () => ({
  supervisor_pid: 42, pairing_host_label: 'Browser Pack', whistle_url: 'http://127.0.0.1:18080',
  whistle: { state: 'running', responding: true, restarts: 0 },
  colliesocket: { state: importedSession ? 'running' : 'not-enrolled', responding: !!importedSession, restarts: 0 },
  enrolled: !!importedSession, relay_enabled: true, local_provider_enabled: false,
  devices: importedSession === automaticSession ? [offlineDevice, automaticDevice] : importedSession ? [offlineDevice] : [],
  devices_verified: true, phone_provider: importedSession ? 'this_computer' : 'no_active_device', remote: null
});

const server = http.createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
  if (req.method === 'POST' && req.url === '/pairing/v1/submit') {
    const request = JSON.parse(body);
    if (request.session_id !== automaticSession || offer.session_id !== automaticSession || importedSession === automaticSession) {
      res.writeHead(404, { 'Content-Type': 'application/json' });
      return res.end('{"error":"invalid_session"}');
    }
    importedSession = automaticSession;
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end(JSON.stringify({ ...JSON.parse(exactReceipt), session_id: automaticSession }));
  }
  if (req.url.startsWith('/api/')) {
    if (req.headers.authorization !== `Bearer ${token}`) {
      res.writeHead(401, { 'Content-Type': 'application/json' });
      return res.end('{"error":"unauthorized"}');
    }
    const route = req.url.slice('/api/'.length);
    apiCalls.push(route);
    let result;
    if (route === 'supervisor_status') result = status();
    else if (route === 'pairing_create') {
      offerCount++;
      const sessionId = [firstSessionId, '22222222-2222-4222-8222-222222222222', automaticSession][offerCount - 1];
      currentOfferJson = offerJson(sessionId, JSON.parse(body).hostLabel, offerCount === 1);
      const submitUrl = `http://127.0.0.1:${server.address().port}/pairing/v1/submit`;
      const payload = offerCount === 2 ? currentOfferJson :
        `{"collie_pairing_transport":1,"submit_url":"${submitUrl}","offer":${currentOfferJson}}`;
      if (offerCount === 1) expectedOffer = payload;
      offer = JSON.parse(currentOfferJson);
      cancelled = false;
      result = { offer_json: currentOfferJson, payload_json: payload, offer, size: 21, path: 'M0 0h1v1z' };
    } else if (route === 'pairing_status') {
      const consumed = importedSession === offer.session_id;
      result = { ...offer, state: cancelled ? 'cancelled' : consumed ? 'consumed' : 'active' };
      if (consumed) result.enrollment = importedSession === automaticSession ? automaticDevice : offlineDevice;
    }
    else if (route === 'pairing_cancel') { cancelled = true; result = { ...offer, state: 'cancelled' }; }
    else if (route === 'pairing_submit') {
      receivedRequest = Buffer.from(JSON.parse(body).requestBase64, 'base64');
      assert.deepEqual(receivedRequest, expectedRequest);
      await new Promise(resolve => setTimeout(resolve, 300));
      importedSession = offer.session_id;
      exactReceipt = `{"pairing_version":1,"session_id":"${offer.session_id}","intent":"pair_bridge","nonce":"AAECAwQFBgcICQoL","ciphertext":"authenticated-receipt"}`;
      result = { receipt_json: exactReceipt, enrollment: status().devices[0] };
    } else {
      res.writeHead(404);
      return res.end('{"error":"not found"}');
    }
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
    return res.end(JSON.stringify(result));
  }
  const file = req.url === '/' || req.url.startsWith('/#') ? 'index.html' : req.url.slice(1).split('?')[0];
  const allowed = new Set(['index.html', 'app.js', 'style.css', 'assets/collie-icon.svg']);
  if (!allowed.has(file)) { res.writeHead(404); return res.end(); }
  const contents = await readFile(path.join(root, 'desktop/ui', file));
  const type = file.endsWith('.js') ? 'text/javascript'
    : file.endsWith('.css') ? 'text/css'
      : file.endsWith('.svg') ? 'image/svg+xml' : 'text/html';
  res.writeHead(200, { 'Content-Type': `${type}; charset=utf-8` });
  res.end(contents);
});

// T3 browser preview fallback: serve the same deterministic fixture without launching a
// local browser, so the real UI can be exercised through the managed headless preview.
if (process.argv.includes('--server')) {
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  console.log(`PAIRING_UI_PORT=${server.address().port}`);
  await new Promise(resolve => {
    process.once('SIGINT', resolve);
    process.once('SIGTERM', resolve);
  });
  await new Promise(resolve => server.close(resolve));
  process.exit(0);
}

let browser;
let websocket;
let serverPort;
let browserDiagnostics = '';
const scratch = process.env.PACK_TEST_SCRATCH || path.join(os.homedir(), 'agent-scratch/collie-pack/phase4a');
await mkdir(scratch, { recursive: true });
const profile = await mkdtemp(path.join(scratch, 'browser-'));
try {
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  serverPort = server.address().port;
  console.log(`UI fixture listening on loopback port ${serverPort}`);
  browser = spawn(browserBin, [
    '--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check',
    '--remote-debugging-port=0', `--user-data-dir=${profile}`,
    '--remote-allow-origins=*', 'about:blank'
  ], { stdio: ['ignore', 'ignore', 'pipe'] });
  browser.stderr.setEncoding('utf8');
  browser.stderr.on('data', data => { browserDiagnostics = (browserDiagnostics + data).slice(-4000); });
  browser.on('error', error => { browserDiagnostics += `\n${error}`; });
  let cdpPort;
  for (let i = 0; i < 100; i++) {
    try {
      const activePort = (await readFile(path.join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')[0];
      cdpPort = Number(activePort);
      if (cdpPort) break;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.ok(cdpPort, `headless browser did not start its isolated DevTools endpoint: ${browserDiagnostics}`);
  console.log('Headless browser launched; connecting through its isolated DevTools endpoint.');
  const targetResponse = await fetch(`http://127.0.0.1:${cdpPort}/json/new?about:blank`, { method: 'PUT' });
  const target = await targetResponse.json();
  websocket = new WebSocket(target.webSocketDebuggerUrl);
  await Promise.race([
    new Promise((resolve, reject) => { websocket.addEventListener('open', resolve, { once: true }); websocket.addEventListener('error', reject, { once: true }); }),
    new Promise((_, reject) => setTimeout(() => reject(new Error('DevTools WebSocket connection timed out')), 10000))
  ]);
  let nextId = 0;
  const pending = new Map();
  const runtimeExceptions = [];
  websocket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Runtime.exceptionThrown') runtimeExceptions.push(message.params.exceptionDetails.text || message.params.exceptionDetails.exception?.description || 'JavaScript exception');
    if (message.id && pending.has(message.id)) {
      const { resolve, reject } = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) reject(new Error(message.error.message)); else resolve(message.result);
    }
  });
  const cdp = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++nextId;
    const timeout = setTimeout(() => { pending.delete(id); reject(new Error(`DevTools call timed out: ${method}`)); }, 10000);
    pending.set(id, { resolve: value => { clearTimeout(timeout); resolve(value); }, reject: error => { clearTimeout(timeout); reject(error); } });
    websocket.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async expression => {
    const result = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.text);
    return result.result.value;
  };
  await cdp('Page.enable');
  await cdp('Runtime.enable');
  await cdp('Page.addScriptToEvaluateOnNewDocument', { source: `sessionStorage.setItem('collie-pack-token', ${JSON.stringify(token)});` });
  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/#enroll` });
  for (let i = 0; i < 100; i++) {
    if (await evaluate("document.readyState === 'complete' && document.querySelector('#pair-new')")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(await evaluate("(await fetch('/api/pairing_status', {method:'POST', headers:{'Content-Type':'application/json'}, body:'{}'})).status"), 401, 'pairing API must reject unauthenticated browser requests');
  assert.equal(await evaluate("document.querySelector('#manual-setup').open"), false, 'Manual setup should start collapsed');
  assert.equal(await evaluate("document.querySelector('#pair-offline').open"), false, 'Encrypted request fallback should start collapsed');
  assert.equal(await evaluate("document.querySelector('#pair-new').disabled"), true, 'pairing consent must be required');
  await evaluate("document.querySelector('#manual-setup summary').click()");
  assert.equal(await evaluate("document.querySelector('#manual-setup').open"), true, 'Manual / air-gapped setup should expand');
  await evaluate("document.querySelector('#pair-consent').click(); document.querySelector('#pair-consent').dispatchEvent(new Event('change', {bubbles:true}))");
  await evaluate("document.querySelector('#pair-new').click()");
  for (let i = 0; i < 100; i++) {
    if (await evaluate("document.querySelector('#pair-offer-json').textContent.length > 0")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(await evaluate("document.querySelector('#pair-offer-json').textContent"), expectedOffer, 'QR must preserve exact wrapper bytes');
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /Waiting for phone/);
  assert.equal(await evaluate("document.querySelector('#pair-qr path').getAttribute('d')"), 'M0 0h1v1z', 'QR must render');
  assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Browser Pack');
  assert.equal(await evaluate("document.querySelector('#pair-provider').textContent"), 'https://push.example.test');
  assert.match(await evaluate("document.querySelector('#pair-countdown').textContent"), /^(?:5:00|4:\d\d)$/);
  for (let i = 0; i < 50 && !apiCalls.includes('pairing_status'); i++) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  await evaluate("document.querySelector('#pair-cancel').click()");
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /cancelled/i);
  await evaluate("document.querySelector('#pair-host-label').value = 'Edited Pack'; document.querySelector('#pair-consent').click(); document.querySelector('#pair-consent').dispatchEvent(new Event('change', {bubbles:true})); document.querySelector('#pair-new').click()");
  for (let i = 0; i < 100; i++) {
    if (await evaluate("document.querySelector('#pair-session').textContent.includes('2222')")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(await evaluate("document.querySelector('#pair-offer-json').textContent"), currentOfferJson, 'second offer bytes must be exact');
  assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Edited Pack');
  assert.equal(await evaluate("document.querySelector('#pair-provider').textContent"), 'Unspecified — chosen in ntfy on your phone');
  await evaluate("document.querySelector('#pair-offline summary').click()");
  await evaluate("document.querySelector('#pair-request').value = '{\"session_id\":\"different-session\"}'; document.querySelector('#pair-request').dispatchEvent(new Event('input')); document.querySelector('#pair-submit').click()");
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /different QR/);
  await evaluate(`document.querySelector('#pair-request').value = ${JSON.stringify(expectedRequest.toString())}; document.querySelector('#pair-request').dispatchEvent(new Event('input', {bubbles:true}))`);
  assert.equal(await evaluate("document.querySelector('#pair-submit').disabled"), false, 'valid bounded sealed request should enable submit');
  const requestFile = path.join(profile, 'sealed-request.json');
  await writeFile(requestFile, expectedRequest);
  const documentNode = await cdp('DOM.getDocument');
  const fileNode = await cdp('DOM.querySelector', { nodeId: documentNode.root.nodeId, selector: '#pair-file' });
  await cdp('DOM.setFileInputFiles', { files: [requestFile], nodeId: fileNode.nodeId });
  for (let i = 0; i < 50; i++) {
    if (await evaluate("document.querySelector('#pair-submit').disabled === false")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  await evaluate("document.querySelector('#pair-submit').click()");
  assert.equal(await evaluate("['pair-new','pair-cancel','pair-submit'].every(id => document.getElementById(id).disabled)"), true, 'session actions should be disabled while submitting');
  for (let i = 0; i < 100; i++) {
    if (await evaluate("document.querySelector('#pair-result').textContent.includes('Phone paired!')")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal(await evaluate("document.querySelector('#pair-receipt')"), null, 'The shared UI should have no receipt control');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /Verified encrypted_v3.*https:\/\/push\.example\.test/);
  assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true, 'consumed QR should be retired');
  await evaluate(`document.querySelector('#pair-request').value = 'x'.repeat(11265); document.querySelector('#pair-request').dispatchEvent(new Event('input', {bubbles:true}))`);
  assert.equal(await evaluate("document.querySelector('#pair-submit').disabled"), true, 'oversized request must be blocked before submission');
  assert.equal(apiCalls.filter(x => x === 'pairing_submit').length, 1, 'only the bounded request should reach the API');
  assert.deepEqual(receivedRequest, expectedRequest);
  await evaluate("document.querySelector('#pair-offline summary').click(); document.querySelector('#pair-new').click()");
  let automatic;
  for (let i = 0; i < 100; i++) {
    automatic = await evaluate("document.querySelector('#pair-offer-json').textContent");
    if (automatic.includes('33333333-3333-4333-8333-333333333333')) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  const wrapper = JSON.parse(automatic);
  assert.equal(wrapper.collie_pairing_transport, 1);
  const submitted = await fetch(wrapper.submit_url, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ session_id: wrapper.offer.session_id })
  });
  assert.equal(submitted.status, 200);
  assert.equal((await submitted.json()).session_id, automaticSession);
  for (let i = 0; i < 100; i++) {
    if (await evaluate("document.querySelector('#pair-result').textContent.includes('https://new.example.test')")) break;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /Phone paired!.*https:\/\/new\.example\.test/);
  assert.equal(await evaluate("document.querySelector('#pair-qr path')"), null);
  for (const route of ['pairing_create', 'pairing_status', 'pairing_cancel', 'pairing_submit']) assert.ok(apiCalls.includes(route), `${route} should be exercised`);
  assert.deepEqual(runtimeExceptions, [], `browser JavaScript exceptions: ${runtimeExceptions.join('; ')}`);
  console.log('Headless browser proof passed: consent, exact offer and QR, countdown, cancel/new QR, offline upload, automatic pairing, matching v3 status, Manual setup, and size rejection.');
} finally {
  websocket?.close();
  if (browser && browser.exitCode === null) {
    browser.kill('SIGTERM');
    await Promise.race([new Promise(resolve => browser.once('exit', resolve)), new Promise(resolve => setTimeout(resolve, 3000))]);
    if (browser.exitCode === null) browser.kill('SIGKILL');
  }
  await new Promise(resolve => server.close(resolve));
  await rm(profile, { recursive: true, force: true });
}
