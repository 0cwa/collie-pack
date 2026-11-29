#!/usr/bin/env node
// Headless real-browser acceptance for the shared Devices UI. No user profile or external account is used.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm } from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '../..');
const browserBin = process.argv[2] || '/usr/lib64/trivalent/trivalent';
const token = 'pairing-ui-test-token';
const offerJson = (sessionId, label, intent, origin) => ' ' + JSON.stringify({
  pairing_version: 1, session_id: sessionId, intent, expires_at: Math.floor(Date.now() / 1000) + 300,
  host_label: label, ...(origin ? { provider_origin: 'https://push.example.test' } : {}),
  vapid_public_key: 'public', server_public_key: 'server'
}) + ' ';
const ids = ['11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222',
  '33333333-3333-4333-8333-333333333333', '44444444-4444-4444-8444-444444444444'];
let offer;
let currentPayload;
let remote = null;
let routeRevision = 1;
let supervisorPid = 42;
let supervisorInstance = 'fixture-instance-1';
let delayRouteCheck = false;
let routeCheckCompletions = 0;
let logsMissing = false;
let extraDevices = [];
let phoneProvider;
let nextPairingError;
let delayPairingCreate = false;
let delayPairingCancel = false;
let expectedPairingAccount = null;
let delayPhoneLogin = false;
const apiCalls = [];
const cancelled = [];
let offerCount = 0;
let consumedSession;
const authRequests = [];
const signedRequest = ' {"session_id":"11111111-1111-4111-8111-111111111111","ciphertext":"synthetic"} ';
let primaryPaired = false;
let linkedPaired = false;
let servicesRunning = true;
let backgroundStatus = null;
const accountId = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const receiverId = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const primary = { account_id: accountId, device_id: 2, label: 'Primary phone', is_primary: true, mode: 'encrypted_v3', active: true, endpoint_origin: 'https://push.example.test' };
const linked = { account_id: accountId, device_id: 2, receiver_id: receiverId, label: 'Linked tablet', is_primary: false, mode: 'encrypted_v4', active: true, state: 'active', endpoint_origin: 'https://new.example.test' };

const status = () => servicesRunning ? ({
  supervisor_pid: supervisorPid, pairing_host_label: 'Browser Pack', whistle_url: 'http://127.0.0.1:18080',
  whistle: { state: 'running', responding: true, restarts: 0 },
  colliesocket: { state: primaryPaired ? 'running' : 'not-enrolled', responding: primaryPaired, restarts: 0 },
  enrolled: primaryPaired, relay_enabled: true, local_provider_enabled: false,
  devices: [...(linkedPaired ? [primary, linked] : primaryPaired ? [primary] : []), ...extraDevices],
  devices_verified: true, phone_provider: phoneProvider || (primaryPaired ? 'this_computer' : 'no_active_device'),
  remote: remote && { ...remote, route_revision: routeRevision, supervisor_instance: supervisorInstance }
}) : null;

const server = http.createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
  if (req.method === 'POST' && req.url === '/pairing/v1/submit') {
    const request = JSON.parse(body);
    if (request.session_id !== offer.session_id || offerCount === 1 || cancelled.includes(offer.session_id) || consumedSession === offer.session_id) {
      res.writeHead(404, { 'Content-Type': 'application/json' });
      return res.end('{"error":"invalid_session"}');
    }
    consumedSession = offer.session_id;
    if (offer.intent === 'add_receiver') linkedPaired = true;
    else primaryPaired = true;
    res.writeHead(200, { 'Content-Type': 'application/json' });
    return res.end(JSON.stringify({ pairing_version: 1, session_id: consumedSession, intent: offer.intent, nonce: 'AAECAwQFBgcICQoL', ciphertext: 'synthetic-receipt' }));
  }
  if (req.url.startsWith('/api/')) {
    if (req.url === '/api/supervisor_status') authRequests.push(req.headers.authorization);
    if (req.headers.authorization === 'Bearer delayed-success') await new Promise(resolve => setTimeout(resolve, 500));
    if (req.headers.authorization === 'Bearer slower-success') await new Promise(resolve => setTimeout(resolve, 1500));
    if (req.headers.authorization !== `Bearer ${token}` && req.headers.authorization !== 'Bearer delayed-success'
      && req.headers.authorization !== 'Bearer slower-success') {
      if (req.headers.authorization === 'Bearer delayed-token') await new Promise(resolve => setTimeout(resolve, 500));
      res.writeHead(401, { 'Content-Type': 'application/json' });
      return res.end('{"error":"unauthorized"}');
    }
    const route = req.url.slice('/api/'.length);
    apiCalls.push(route);
    if (nextPairingError?.route === route) {
      if (route === 'clear_route') {
        const payload = JSON.parse(body);
        assert.deepEqual(payload.expectedIdentity, { supervisor_pid: supervisorPid, supervisor_instance: supervisorInstance, route_revision: routeRevision },
          'clear requests must carry the exact identity shown in the confirmation');
      }
      res.writeHead(400, { 'Content-Type': 'application/json' });
      const { error } = nextPairingError;
      nextPairingError = undefined;
      return res.end(JSON.stringify({ error }));
    }
    let result;
    if (route === 'supervisor_status') result = status();
    else if (route === 'background_status') result = backgroundStatus;
    else if (route === 'stop_hosting') {
      await new Promise(resolve => setTimeout(resolve, 500));
      servicesRunning = false;
      result = null;
    } else if (route === 'start_hosting') {
      servicesRunning = true;
      result = {};
    } else if (route === 'clear_route') {
      const payload = JSON.parse(body);
      assert.deepEqual(payload.expectedIdentity, { supervisor_pid: supervisorPid, supervisor_instance: supervisorInstance, route_revision: routeRevision });
      routeRevision++;
      remote = null;
      result = status();
    }
    else if (route === 'logs_info') {
      const logs = [
        ['supervisor', 'supervisor.log', 'Supervisor'], ['colliesocket', 'colliesocket.log', 'CollieSocket relay'],
        ['whistle_local', 'whistle.log', 'Local KDE push server'], ['whistle_public', 'whistle-public.log', 'Public phone push server'],
        ['connector', 'tunnel.log', 'Tunnel connector'], ['backup', 'barkup.log', 'Collie Barkup']
      ];
      result = { logs_dir: '/srv/collie-pack/logs', runtime_kind: 'headless', source: 'supervisor', files: logs.map(([id, file_name, label], index) => ({ id, file_name, label, exists: !logsMissing && index === 0 })) };
    }
    else if (route === 'check_route') {
      const measuredStatus = status();
      const measured = measuredStatus.remote;
      if (delayRouteCheck) await new Promise(resolve => setTimeout(resolve, 2500));
      const current = status().remote;
      result = { reachable: true, subscribers_need_token: true,
        detail: 'Pack observed expected health and anonymous-denial responses.', health_result: 'healthy',
        anonymous_result: 'whistle_denied_anonymous', route_identity: {
          supervisor_pid: measuredStatus.supervisor_pid, supervisor_instance: measured.supervisor_instance, route_revision: measured.route_revision
        }, superseded: !current || current.route_revision !== measured.route_revision };
      routeCheckCompletions++;
    }
    else if (route === 'pairing_create') {
      if (delayPairingCreate) await new Promise(resolve => setTimeout(resolve, 500));
      const sessionId = ids[offerCount++];
      const { hostLabel, intent, accountId: selectedAccount } = JSON.parse(body);
      assert.equal(hostLabel, 'Browser Pack');
      assert.equal(intent, offerCount === 4 ? 'add_receiver' : 'pair_bridge');
      assert.equal(selectedAccount, expectedPairingAccount, 'pairing_create must send the exact selected account ID');
      expectedPairingAccount = null;
      const signedOffer = offerJson(sessionId, hostLabel, intent, offerCount === 2);
      const submitUrl = 'http://127.0.0.1:' + server.address().port + '/pairing/v1/submit';
      const bridgeField = intent === 'add_receiver' ? ',"bridge_device_id":2' : '';
      currentPayload = offerCount === 1 ? signedOffer :
        '{"collie_pairing_transport":1,"submit_url":' + JSON.stringify(submitUrl) + bridgeField + ',"offer":' + signedOffer + '}';
      offer = JSON.parse(signedOffer);
      result = { offer_json: signedOffer, payload_json: currentPayload, offer, size: 21, path: 'M' + offerCount + ' 0h1v1z' };
    } else if (route === 'pairing_status') {
      const consumed = consumedSession === offer.session_id;
      result = { ...offer, state: cancelled.includes(offer.session_id) ? 'cancelled' : consumed ? 'consumed' : 'active' };
      if (consumed) result.enrollment = offer.intent === 'add_receiver' ? linked : primary;
    } else if (route === 'pairing_cancel') {
      const { sessionId } = JSON.parse(body);
      assert.equal(sessionId, offer.session_id);
      if (delayPairingCancel) await new Promise(resolve => setTimeout(resolve, 500));
      cancelled.push(sessionId);
      result = { ...offer, state: 'cancelled' };
    } else if (route === 'pairing_submit') {
      assert.equal(offer.session_id, ids[0]);
      assert.equal(Buffer.from(JSON.parse(body).requestBase64, 'base64').toString(), signedRequest);
      consumedSession = offer.session_id;
      primaryPaired = true;
      result = { receipt_json: '{"ciphertext":"synthetic-receipt"}', enrollment: primary };
    } else if (route === 'enrollment_revoke') {
      assert.deepEqual(JSON.parse(body), { accountId, receiverId });
      Object.assign(linked, { active: false, state: 'revoked', endpoint_origin: null });
      result = { revoked: true };
    } else {
      res.writeHead(404);
      return res.end('{"error":"not found"}');
    }
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
    return res.end(JSON.stringify(result));
  }
  const requestUrl = new URL(req.url, 'http://127.0.0.1');
  const file = requestUrl.pathname === '/' ? 'index.html' : requestUrl.pathname.slice(1);
  const allowed = new Set(['index.html', 'app.js', 'style.css', 'assets/collie-icon.png',
    'assets/manrope.ttf', 'assets/sora.ttf']);
  if (!allowed.has(file)) { res.writeHead(404); return res.end(); }
  let contents = await readFile(path.join(root, 'desktop/ui', file));
  if (file === 'index.html' && requestUrl.searchParams.has('desktop-proof')) {
    const syntheticStatus = JSON.stringify(status());
    const syntheticBackground = JSON.stringify(backgroundStatus);
    const prelude = `<script>window.__proofBackgroundStatus=${syntheticBackground};window.__TAURI__={core:{invoke:async(command)=>{if(command==='supervisor_status')return ${syntheticStatus};if(command==='background_status')return window.__proofBackgroundStatus;if(command==='kup_status')return {state:'not_running'};throw new Error('synthetic desktop fixture has no '+command+' response')}}};</script>`;
    contents = contents.toString('utf8').replace('<script src="app.js"></script>', `${prelude}<script src="app.js"></script>`);
  }
  const type = file.endsWith('.js') ? 'text/javascript'
    : file.endsWith('.css') ? 'text/css'
      : file.endsWith('.png') ? 'image/png' : file.endsWith('.ttf') ? 'font/ttf' : 'text/html';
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
let browserExited;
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
    '--remote-allow-origins=*', ...process.argv.slice(3), 'about:blank'
  ], { stdio: ['ignore', 'ignore', 'pipe'] });
  browserExited = new Promise(resolve => browser.once('exit', resolve));
  browser.stderr.setEncoding('utf8');
  browser.stderr.on('data', data => { browserDiagnostics = (browserDiagnostics + data).slice(-4000); });
  browser.on('error', error => { browserDiagnostics += `\n${error}`; });
  let cdpPort;
  for (let i = 0; i < 200; i++) {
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
  let dialog;
  websocket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Runtime.exceptionThrown') runtimeExceptions.push(message.params.exceptionDetails.text || message.params.exceptionDetails.exception?.description || 'JavaScript exception');
    if (message.method === 'Page.javascriptDialogOpening') dialog = message.params;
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
    if (result.exceptionDetails) {
      const detail = result.exceptionDetails;
      throw new Error(detail.exception?.description || detail.text);
    }
    return result.result.value;
  };
  async function waitFor(check, message) {
    for (let i = 0; i < 100; i++) {
      if (await check()) return;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    assert.fail(message);
  }
  await cdp('Page.enable');
  await cdp('Runtime.enable');
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/#hosting` });
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#pair-new')?.disabled"), 'Pair phone was available before sign-in');
  await waitFor(() => evaluate("document.querySelector('header img').naturalWidth > 0"), 'Pack icon did not load');
  assert.equal(await evaluate("document.querySelector('#web-token-input').type"), 'password', 'web session token must use a masked field');
  assert.equal(await evaluate("fetch('/api/pairing_status', {method:'POST', headers:{'Content-Type':'application/json'}, body:'{}'}).then(response => response.status)"), 401);
  await evaluate("document.querySelector('#web-sign-in').click(); document.querySelector('#web-token-input').value='   '; document.querySelector('#web-auth-form').requestSubmit()");
  assert.equal(await evaluate("document.querySelector('#web-token-input').getAttribute('aria-invalid')"), 'true');
  assert.match(await evaluate("document.querySelector('#web-auth-error').textContent"), /Paste the session token/);
  await evaluate("document.querySelector('#web-token-input').value='delayed-token'; document.querySelector('#web-auth-form').requestSubmit()");
  await waitFor(() => evaluate("document.querySelector('#web-auth-error').textContent === 'Checking session token…'"), 'token validation did not show pending feedback');
  assert.equal(await evaluate("sessionStorage.getItem('collie-pack-token')"), null, 'an unverified token must not be stored');
  await click('#web-auth-cancel');
  assert.equal(await evaluate("document.activeElement.id"), 'web-sign-in');
  await click('#web-sign-in');
  await evaluate("window.__proofOriginalFetch = window.fetch; window.fetch = new Proxy(window.fetch, { apply(target, receiver, args) { if (args[0] === '/api/supervisor_status' && args[1]?.headers?.Authorization === 'Bearer unavailable-token') return Promise.reject(new TypeError('offline fixture')); return Reflect.apply(target, receiver, args); } }); document.querySelector('#web-token-input').value='unavailable-token'; document.querySelector('#web-auth-form').requestSubmit()");
  await waitFor(() => evaluate("document.querySelector('#web-auth-error').textContent.includes('Could not reach')"), 'unreachable server was not distinguished from a rejected token');
  assert.equal(await evaluate("sessionStorage.getItem('collie-pack-token')"), null, 'an unreachable candidate must not be stored');
  assert.equal(await evaluate("document.querySelector('#web-token-input').value"), '', 'the unreachable candidate must be cleared');
  await evaluate("window.fetch = window.__proofOriginalFetch; delete window.__proofOriginalFetch; document.querySelector('#web-token-input').value='delayed-success'; document.querySelector('#web-auth-form').requestSubmit()");
  await waitFor(() => evaluate("document.querySelector('#web-auth-error').textContent === 'Checking session token…'"), 'delayed successful token validation did not start');
  await waitFor(() => authRequests.includes('Bearer delayed-success'), 'first pending sign-in did not reach the fixture');
  await click('#web-auth-cancel');
  assert.equal(await evaluate("sessionStorage.getItem('collie-pack-token')"), null, 'cancelling a pending success must not persist its candidate');
  await click('#web-sign-in');
  await evaluate("document.querySelector('#web-token-input').value='slower-success'; document.querySelector('#web-auth-form').requestSubmit()");
  await waitFor(() => evaluate("document.querySelector('#web-auth-error').textContent === 'Checking session token…'"), 'replacement sign-in did not start');
  await waitFor(() => authRequests.includes('Bearer slower-success'), 'replacement sign-in did not reach the fixture');
  await new Promise(resolve => setTimeout(resolve, 700));
  assert.equal(await evaluate("document.querySelector('#web-auth-submit').disabled"), true,
    'the cancelled attempt must not clear the newer sign-in pending state');
  assert.equal(await evaluate("document.querySelector('#web-auth-error').textContent"), 'Checking session token…',
    'the newer sign-in must remain pending until its own response arrives');
  await waitFor(() => evaluate("document.querySelector('#web-auth').hidden && sessionStorage.getItem('collie-pack-token') === 'slower-success'"),
    'new sign-in did not finish after the cancelled attempt returned');
  await new Promise(resolve => setTimeout(resolve, 900));
  assert.equal(await evaluate("sessionStorage.getItem('collie-pack-token')"), 'slower-success', 'the cancelled attempt must not replace the newer token');
  assert.equal(await evaluate("document.body.innerText.includes('delayed-success') || document.body.innerText.includes('slower-success') || document.body.innerText.includes('unavailable-token')"), false, 'token drafts must not appear in the page text');
  await evaluate("sessionStorage.setItem('collie-pack-token', 'wrong-token'); location.reload()");
  await waitFor(() => evaluate("document.readyState === 'complete' && !!document.querySelector('#web-sign-in')"), 'page did not reload for persisted-token rejection');
  await waitFor(() => evaluate("document.querySelector('#web-sign-in').hidden === false && !sessionStorage.getItem('collie-pack-token')"), 'a persisted rejected token was not cleared');
  await evaluate("document.querySelector('#web-sign-in').click(); document.querySelector('#web-token-input').value='wrong-token'; document.querySelector('#web-auth-form').requestSubmit()");
  await waitFor(() => evaluate("document.querySelector('#background-state').textContent.includes('token was rejected')"
    + " && document.querySelector('#pair-new').disabled && !sessionStorage.getItem('collie-pack-token') && !document.querySelector('#web-auth').hidden"),
    'an invalid token did not show a recovery message and keep pairing unavailable');
  dialog = null;
  await evaluate(`document.querySelector('#web-token-input').value=${JSON.stringify(token)}; document.querySelector('#web-auth-form').requestSubmit()`);
  await waitFor(() => evaluate("document.querySelector('#web-auth').hidden && document.querySelector('#web-sign-in').hidden"), 'web sign-in did not allow retry after an invalid token');
  await evaluate("window.__proofOriginalFetch = window.fetch; window.__proofOfflineStatus = false; window.fetch = new Proxy(window.fetch, { apply(target, receiver, args) { if (window.__proofOfflineStatus && args[0] === '/api/supervisor_status') return Promise.reject(new TypeError('offline status fixture')); return Reflect.apply(target, receiver, args); } })");
  await evaluate("window.__proofOfflineStatus = true; refreshHosting({force:true})");
  await waitFor(() => evaluate("document.querySelector('#background-state').textContent.includes('current service state is unknown')"),
    'an unreachable status check did not retain and mark the last known service state');
  assert.match(await evaluate("document.querySelector('#background-state').textContent"), /Showing last known status/);
  assert.equal(await evaluate("document.querySelector('#start-stop').hidden"), true, 'service controls must stay unavailable while status is unreachable');
  await evaluate("window.__proofOfflineStatus = false; refreshHosting({force:true})");
  await waitFor(() => evaluate("!document.querySelector('#background-state').textContent.includes('current service state is unknown')"),
    'a successful status refresh did not clear the uncertainty message');
  await evaluate("window.fetch = window.__proofOriginalFetch; delete window.__proofOriginalFetch; delete window.__proofOfflineStatus");
  await evaluate("document.querySelector('nav a[href=\"#enroll\"]').click()");
  await waitFor(() => evaluate("!document.querySelector('#pair-new').disabled"), 'Pair phone did not become available');
  assert.ok(await evaluate("document.activeElement.id === 'enroll-title' && getComputedStyle(document.activeElement).outlineStyle === 'none'"));
  for (const type of ['keyDown', 'keyUp']) {
    await cdp('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
  }
  assert.ok(await evaluate("document.activeElement.id === 'pair-new' && getComputedStyle(document.activeElement).outlineStyle === 'solid'"));
  assert.equal(await evaluate("document.querySelector('#pair-new').textContent"), 'Pair phone');
  assert.equal(await evaluate("document.querySelector('#enroll input[type=file], #manual-setup, #pair-host-label, #pair-consent, #pair-offer-json, #pair-receipt')"), null);
  assert.equal(await evaluate("document.querySelector('#pair-linked-row').hidden"), true);
  assert.equal(await evaluate("document.querySelector('#pair-fallback').hidden"), true);

  async function click(selector) {
    await evaluate('document.querySelector(' + JSON.stringify(selector) + ').click()');
  }
  async function showQr(number, button = '#pair-new') {
    await click(button);
    await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M" + number + " 0h1v1z'"), 'QR was not rendered');
    assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Browser Pack');
    assert.match(await evaluate("document.querySelector('#pair-countdown').textContent"), /^(?:5:00|4:\d\d)$/);
  }
  async function submitQr(intent) {
    const wrapper = JSON.parse(currentPayload);
    assert.equal(wrapper.offer.intent, intent);
    if (intent === 'add_receiver') assert.equal(wrapper.bridge_device_id, 2);
    const submitted = await fetch(wrapper.submit_url, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ session_id: wrapper.offer.session_id })
    });
    assert.equal(submitted.status, 200);
    assert.equal((await submitted.json()).session_id, wrapper.offer.session_id);
    const result = intent === 'add_receiver' ? 'Linked device paired' : 'Phone paired';
    await waitFor(() => evaluate(`document.querySelector('#pair-result').textContent.includes(${JSON.stringify(result)})`), 'consumed QR did not show a result');
    assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true);
  }
  nextPairingError = { route: 'pairing_create', error: 'unexpected diagnostic mentioning invalid_enrollment' };
  await click('#pair-new');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.includes('could not confirm whether it created a QR')"), 'an uncertain QR creation result did not explain how to recover');
  assert.doesNotMatch(await evaluate("document.querySelector('#pair-msg').textContent"), /invalid_enrollment|diagnostic/);
  await showQr(1);
  assert.match(await evaluate("document.querySelector('#pair-route-help').textContent"), /could not open a local pairing address/);
  assert.equal(await evaluate("document.querySelector('#pair-fallback').hidden"), false);
  assert.equal(await evaluate("document.querySelector('#pair-fallback').open"), false);
  await click('#pair-fallback summary');
  async function enter(text) {
    await evaluate("document.querySelector('#pair-request').value = " + JSON.stringify(text)
      + "; document.querySelector('#pair-request').dispatchEvent(new Event('input'))");
  }
  await enter('x'.repeat(11265));
  assert.equal(await evaluate("document.querySelector('#pair-submit').disabled"), true);
  await enter('{"session_id":"different-session"}');
  await click('#pair-submit');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /different QR/);
  assert.equal(apiCalls.includes('pairing_submit'), false);
  await enter(signedRequest);
  for (const code of ['epoch_conflict', 'invalid_enrollment']) {
    const requestsBefore = apiCalls.filter(route => route === 'pairing_submit').length;
    nextPairingError = { route: 'pairing_submit', error: code };
    await click('#pair-submit');
    await waitFor(() => apiCalls.filter(route => route === 'pairing_submit').length > requestsBefore
      && evaluate("!document.querySelector('#pair-submit').disabled && document.querySelector('#pair-result').textContent.includes('CollieSocket rejected this pairing request')"),
    'relay rejection did not show a plain recovery message');
    assert.doesNotMatch(await evaluate("document.querySelector('#pair-result').textContent"), /epoch_conflict|invalid_enrollment/);
  }
  await click('#pair-submit');
  await waitFor(() => evaluate("document.querySelector('#pair-result').textContent.includes('Pairing request accepted. Check Collie IM')"), 'pasted request did not report acceptance');
  assert.equal(await evaluate("document.querySelector('#pair-fallback').hidden && !document.querySelector('#pair-request').value"), true);

  await showQr(2);
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /Notification relay\. Scan this QR code, then tap Pair/);
  assert.match(await evaluate("document.querySelector('#pair-provider').textContent"), /https:\/\/push\.example\.test/);
  await submitQr('pair_bridge');
  await waitFor(() => evaluate("!document.querySelector('#pair-linked').disabled"), 'linked pairing did not become available');
  await showQr(3);
  nextPairingError = { route: 'pairing_cancel', error: 'session_expired' };
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.startsWith('This QR expired.')"), 'expired QR did not show a recovery action');
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.includes('cancelled')"), 're-pair was not cancelled');
  assert.deepEqual(cancelled, [ids[2]]);
  assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true);

  const accountTwo = 'cccccccc-cccc-4ccc-8ccc-cccccccccccc';
  const accountThree = 'dddddddd-dddd-4ddd-8ddd-dddddddddddd';
  extraDevices = [
    { ...primary, account_id: accountTwo, device_id: 3, label: 'Work phone' },
    { ...primary, account_id: accountThree, device_id: 4, label: 'Work phone' }
  ];
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelectorAll('#pair-account option').length === 4"), 'eligible accounts were not shown');
  assert.equal(await evaluate("document.querySelector('#pair-account').hidden"), false);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#pair-account option')].slice(1).map(option => option.value)"), [accountId, accountTwo, accountThree]);
  const duplicateLabels = await evaluate("[...document.querySelectorAll('#pair-account option')].slice(1).map(option => option.textContent)");
  assert.equal(new Set(duplicateLabels).size, 3, 'duplicate account labels must have unambiguous short suffixes');
  assert.ok(duplicateLabels.every(label => !label.includes(accountId) && !label.includes(accountTwo) && !label.includes(accountThree)), 'raw account IDs must not be displayed');
  const collisionTargetId = '12345678-1234-4abc-8abc-123456789abc';
  const collisionDevices = [8, 12, 16, 20, 24, 28, 32, 36].map((length, index) => ({
    account_id: `00000000-0000-4000-8000-${String(index + 1).padStart(12, '0')}`,
    label: `Phone (ID ending in ${collisionTargetId.slice(-length)})`
  })).concat([
    { account_id: '99999999-9999-4999-8999-999999999999', label: 'Phone' },
    { account_id: collisionTargetId, label: 'Phone' }
  ]);
  const collisionLabels = await evaluate(`Array.from(accountLabels(${JSON.stringify(collisionDevices)}).values())`);
  assert.equal(new Set(collisionLabels).size, collisionLabels.length, 'suffix collisions must fall back to a unique numbered account label');
  assert.match(collisionLabels.at(-1), /Phone \(account \d+\)/, 'exhausted suffixes must use the numbered fallback');
  await evaluate(`document.querySelector('#pair-account').value=${JSON.stringify(accountTwo)}; document.querySelector('#pair-account').dispatchEvent(new Event('change'))`);
  extraDevices[0].label = 'Work tablet';
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelectorAll('#pair-account option')[2].textContent === 'Work tablet'"), 'a label-only update did not refresh account options');
  assert.equal(await evaluate("document.querySelector('#pair-account').value"), accountTwo, 'selected account ID must survive a label refresh');
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M8 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  delayPairingCancel = true;
  const cancelsBeforeMissingAccount = apiCalls.filter(route => route === 'pairing_cancel').length;
  const createsBeforeMissingAccount = apiCalls.filter(route => route === 'pairing_create').length;
  await click('#pair-linked');
  await waitFor(() => apiCalls.filter(route => route === 'pairing_cancel').length > cancelsBeforeMissingAccount && evaluate("document.querySelector('#pair-account').disabled"), 'existing offer was not retired before re-creating a QR');
  extraDevices = [extraDevices[1]];
  delayPairingCancel = false;
  await waitFor(() => evaluate("!document.querySelector('#pair-account').disabled && document.querySelector('#pair-msg').textContent.includes('no longer eligible')"), 'a disappeared account was not rejected after cancellation');
  assert.equal(apiCalls.filter(route => route === 'pairing_create').length, createsBeforeMissingAccount, 'Pack must not create a linked offer for a disappeared account');
  extraDevices = [
    { ...primary, account_id: accountTwo, device_id: 3, label: 'Work tablet' },
    { ...primary, account_id: accountThree, device_id: 4, label: 'Work phone' }
  ];
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelectorAll('#pair-account option').length === 4"), 'eligible accounts were not restored');
  await evaluate(`document.querySelector('#pair-account').value=${JSON.stringify(accountTwo)}; document.querySelector('#pair-account').dispatchEvent(new Event('change'))`);
  expectedPairingAccount = accountTwo;
  delayPairingCreate = true;
  await click('#pair-linked');
  await waitFor(() => apiCalls.filter(route => route === 'pairing_create').length === 4 && evaluate("document.querySelector('#pair-account').disabled"), 'account selection was not disabled during QR creation');
  await evaluate(`document.querySelector('#pair-account').value=${JSON.stringify(accountThree)}; document.querySelector('#pair-account').dispatchEvent(new Event('change'))`);
  await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M4 0h1v1z'"), 'linked QR creation did not finish');
  assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Browser Pack');
  assert.match(await evaluate("document.querySelector('#pair-countdown').textContent"), /^(?:5:00|4:\d\d)$/);
  delayPairingCreate = false;
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /Notification relay\. Scan this QR code, then tap Add device/);
  await submitQr('add_receiver');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /Encrypted CollieSocket.*https:\/\/new\.example\.test/);
  extraDevices = [];
  await waitFor(() => evaluate("document.querySelectorAll('#devices-list li').length === 2"), 'linked device did not appear');
  assert.match(await evaluate("document.querySelector('#devices-list li:first-child').innerText"), /Primary phone\s+Encrypted CollieSocket\s+Primary · Active/);
  assert.match(await evaluate("document.querySelector('#devices-list li:last-child').innerText"), /Linked tablet\s+Encrypted CollieSocket\s+Linked · Active/);
  const relayMode = () => evaluate("document.querySelector('#relay-mode').textContent");
  assert.equal(await relayMode(), 'Encrypted CollieSocket', 'encrypted versions have the same protection summary');
  const legacy = { label: 'Legacy phone', mode: 'legacy_unkeyed', active: true, endpoint_origin: 'https://legacy.example.test' };
  extraDevices = [legacy];
  await waitFor(async () => await relayMode() === 'Mixed encrypted and legacy push', 'active legacy and encrypted devices were not shown as mixed');
  assert.match(await evaluate("document.querySelector('#devices-list li:last-child').innerText"), /Legacy phone\s+Legacy MollySocket/);
  assert.match(await evaluate("document.querySelector('#legacy-push-note').innerText"), /unencrypted wake signals.*manual/);
  extraDevices = [{ ...legacy, active: null }];
  await waitFor(async () => await relayMode() === 'Encrypted CollieSocket · Some devices unverified', 'uncertain activity was treated as confirmed legacy use');
  assert.equal(await evaluate("document.querySelector('#legacy-push-note').hidden"), true);
  extraDevices = [{ label: 'Unknown phone', mode: 'unknown', active: true }];
  await waitFor(() => evaluate("document.querySelector('#devices-list li:last-child').innerText.includes('Protection unverified')"), 'unknown push type did not have a plain label');
  extraDevices = [];
  await waitFor(() => evaluate("document.querySelectorAll('#devices-list li').length === 2"), 'test devices remained visible');
  const confirmRevocation = async accept => {
    dialog = undefined;
    await evaluate("void setTimeout(() => document.querySelector('.device-revoke').click(), 0)");
    await waitFor(() => dialog, 'revoke confirmation did not open');
    assert.equal(dialog.type, 'confirm');
    assert.match(dialog.message, /Linked tablet/);
    await cdp('Page.handleJavaScriptDialog', { accept });
  };
  await confirmRevocation(false);
  assert.equal(apiCalls.includes('enrollment_revoke'), false, 'dismissing confirmation must preserve access');
  await confirmRevocation(true);
  await waitFor(() => evaluate("document.querySelector('#devices-list li:last-child').innerText.includes('Revoked')"), 'revoked state did not appear');
  assert.match(await evaluate("document.querySelector('#devices-list li:first-child').innerText"), /Primary · Active/);
  assert.equal(await evaluate("document.querySelector('.device-revoke')"), null);
  assert.equal(apiCalls.filter(route => route === 'pairing_submit').length, 3);
  assert.ok(!apiCalls.some(route => ['import_enrollment', 'get_phone_link'].includes(route)));
  routeRevision++;
  remote = { public_url: 'https://push.example.test', endpoint_policy: 'self_hosted_only',
    route: { kind: 'url' }, tls_ends: 'Your HTTPS proxy', provider: { state: 'running', responding: false } };
  await waitFor(() => evaluate("document.querySelector('#pair-new').disabled"), 'Pair phone allowed an unavailable required push server');
  assert.equal(await evaluate("document.querySelector('#pair-provider-setup').hidden"), true);
  await click('nav a[href="#remote"]');
  assert.equal(await evaluate("document.querySelector('[data-public-provider]').hidden"), true);
  remote = { ...remote, provider: { state: 'running', responding: true } };
  await waitFor(() => evaluate("!document.querySelector('[data-public-provider]').hidden"), 'active route details not shown');
  assert.equal(await evaluate("document.querySelector('#remote-tls').textContent"), 'Your HTTPS proxy');
  await click('nav a[href="#hosting"]');
  await waitFor(() => evaluate("!document.querySelector('#hosting').hidden"), 'Overview did not open');
  await click('#hosting details summary');
  assert.match(await evaluate("document.querySelector('#hosting').innerText"), /Legacy MollySocket sends unencrypted wake signals/);
  assert.match(await evaluate("document.querySelector('#relay-endpoints').innerText"), /https:\/\/push\.example\.test/);
  phoneProvider = 'unverified';
  await waitFor(() => evaluate("document.querySelector('#provider-warning').innerText.includes('phone is set up to receive push')"), 'unverified push destination was not explained');
  phoneProvider = 'different_origin';
  await waitFor(() => evaluate("document.querySelector('#provider-warning').innerText.includes('receive push from a server other than')"), 'different push destination was not explained');
  assert.doesNotMatch(await evaluate("document.querySelector('#provider-warning').innerText"), /enrolled|endpoint/);
  assert.equal(await evaluate("getComputedStyle(document.querySelector('.route')).gridTemplateColumns.split(' ').length"), 4);
  await click('nav a[href="#remote"]');
  assert.equal(apiCalls.filter(route => route === 'logs_info').length, 0, 'normal status polling must not disclose log paths');
  await click('#logs-open');
  await waitFor(() => evaluate("!document.querySelector('#logs-panel').hidden && document.querySelector('#logs-path').textContent === '/srv/collie-pack/logs'"), 'on-demand host log location was not shown');
  assert.equal(apiCalls.filter(route => route === 'logs_info').length, 1);
  assert.match(await evaluate("document.querySelector('#logs-context').textContent"), /running headless supervisor/);
  assert.match(await evaluate("document.querySelector('#logs-files').innerText"), /whistle-public\.log.*tunnel\.log.*barkup\.log/s);
  await click('#logs-copy');
  await waitFor(() => evaluate("!document.querySelector('#logs-copy-status').hidden"), 'copy action gave no result');
  assert.match(await evaluate("document.querySelector('#logs-copy-status').textContent"), /Copied|Copy was unavailable/);
  await click('#logs-close');
  assert.equal(await evaluate("document.activeElement.id"), 'logs-open', 'closing diagnostics restores focus');
  logsMissing = true;
  await click('#remote-logs-open');
  await waitFor(() => evaluate("!document.querySelector('#logs-empty').hidden"), 'missing log files were not explained');
  await click('#logs-close');
  assert.equal(await evaluate("document.activeElement.id"), 'remote-logs-open');
  logsMissing = false;
  assert.doesNotMatch(JSON.stringify(status()), /srv\/collie-pack\/logs/, 'routine status must omit log paths');
  await waitFor(() => evaluate("!document.querySelector('#remote-clear').hidden"), 'configured public server action was not shown');
  await click('#remote-check');
  await waitFor(() => evaluate("document.querySelector('#remote-check-msg').textContent.includes('Test my push in Collie IM')"), 'route observation did not keep phone delivery separate');
  assert.equal(apiCalls.filter(route => route === 'check_route').length, 1);
  delayRouteCheck = true;
  await click('#remote-check');
  await waitFor(() => apiCalls.filter(route => route === 'check_route').length === 2, 'same-URL route check did not start');
  routeRevision++; // Another authenticated browser tab resaved the same URL while this request was pending.
  await waitFor(() => routeCheckCompletions === 2, 'delayed route check did not finish');
  assert.doesNotMatch(await evaluate("document.querySelector('#remote-check-msg').textContent"), /Pack observed expected health/,
    'cross-client same-URL change must not display the old route result');
  await click('#remote-check');
  await waitFor(() => apiCalls.filter(route => route === 'check_route').length === 3, 'route check did not start before supervisor restart');
  supervisorPid++;
  supervisorInstance = 'fixture-instance-2';
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelector('#remote-check-msg').textContent === ''"),
    'supervisor restart did not invalidate the in-flight route result');
  await waitFor(() => routeCheckCompletions === 3, 'route check did not finish after supervisor restart');
  assert.doesNotMatch(await evaluate("document.querySelector('#remote-check-msg').textContent"), /Pack observed expected health/,
    'a result from the previous supervisor must not be displayed');
  delayRouteCheck = false;
  remote = { ...remote, active: false, start_error: 'Synthetic connector startup failure.', provider: { state: 'stopped', responding: false } };
  await waitFor(() => evaluate("document.querySelector('#remote-start-error').textContent.includes('Synthetic connector startup failure')"), 'saved but inactive route failure was not displayed');
  assert.equal(await evaluate("document.querySelector('#remote-check').disabled"), true);
  assert.equal(await evaluate("document.querySelector('#remote-change').hidden"), false, 'inactive saved route must remain editable');
  assert.equal(await evaluate("document.querySelector('#remote-clear').hidden"), false, 'inactive saved route must remain clearable');
  assert.equal(await evaluate("document.querySelector('[data-public-provider]').hidden"), true, 'credentials must stay hidden without a responding provider');
  remote = { ...remote, active: true, start_error: null, provider: { state: 'running', responding: true } };
  await waitFor(() => evaluate("!document.querySelector('[data-public-provider]').hidden"), 'recovered route did not restore provider details');
  const clearCallsBefore = apiCalls.filter(route => route === 'clear_route').length;
  await click('#remote-clear');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open && document.activeElement.id === 'confirm-cancel'"), 'clear confirmation did not open with safe focus');
  assert.match(await evaluate("document.querySelector('#confirm-body').innerText"), /Phones using https:\/\/push\.example\.test.*stop receiving/);
  assert.match(await evaluate("document.querySelector('#confirm-body').innerText"), /supervisor 43, instance fixture-instance-2, revision/);
  await click('#confirm-cancel');
  assert.equal(apiCalls.filter(route => route === 'clear_route').length, clearCallsBefore, 'cancelling clear must send no request');
  assert.equal(await evaluate("document.activeElement.id"), 'remote-clear');
  await click('#remote-clear');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'clear confirmation did not open for supervisor-restart proof');
  supervisorPid++;
  supervisorInstance = 'fixture-instance-3';
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("!document.querySelector('#confirm-dialog').open"), 'supervisor restart left a stale clear confirmation open');
  assert.equal(apiCalls.filter(route => route === 'clear_route').length, clearCallsBefore,
    'supervisor restart must close clear confirmation without sending a request');
  await click('#remote-clear');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'clear confirmation did not reopen for target-change proof');
  routeRevision++;
  remote = { ...remote, public_url: 'https://new.example.test', route: { kind: 'cloudflare', hostname: 'new.example.test' } };
  await waitFor(() => evaluate("!document.querySelector('#confirm-dialog').open && document.querySelector('#remote-url').textContent === 'https://new.example.test'"), 'changed route target did not require a fresh confirmation');
  assert.equal(apiCalls.filter(route => route === 'clear_route').length, clearCallsBefore, 'target change must close the old question without a request');
  await click('#remote-clear');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'clear confirmation did not reopen');
  assert.match(await evaluate("document.querySelector('#confirm-body').innerText"), /deletes the saved Cloudflare tunnel token/);
  nextPairingError = { route: 'clear_route', error: 'fixture clear failure' };
  await click('#confirm-ok');
  await waitFor(() => evaluate("!document.querySelector('#remote-clear').disabled && document.querySelector('#remote-msg').textContent.includes('changed partly')"), 'failed route clear did not report refreshed observed state');
  assert.equal(apiCalls.filter(route => route === 'clear_route').length, clearCallsBefore + 1, 'failed confirm must send one clear request');
  assert.equal(await evaluate("document.querySelector('#remote-current').hidden"), false);
  assert.match(await evaluate("document.querySelector('#remote-msg').textContent"), /https:\/\/new\.example\.test/);
  await click('#remote-clear');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'failed clear did not allow a fresh confirmation');
  await click('#confirm-ok');
  await waitFor(() => evaluate("document.querySelector('#remote-current').hidden && document.activeElement.id === 'remote-title'"), 'confirmed public server removal did not refresh its target and focus');
  assert.equal(apiCalls.filter(route => route === 'clear_route').length, clearCallsBefore + 2, 'retry confirm must send one additional clear request');
  assert.equal(await evaluate("document.querySelector('#allow-external').checked"), false);
  assert.match(await evaluate("document.querySelector('#remote-msg').textContent"), /saved Cloudflare token deleted/);
  await click('nav a[href="#hosting"]');
  await waitFor(() => evaluate("!document.querySelector('#hosting').hidden"), 'Overview did not reopen');
  const stopCallsBefore = apiCalls.filter(route => route === 'stop_hosting').length;
  await click('#start-stop');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open && document.activeElement.id === 'confirm-cancel'"), 'stop confirmation did not open with safe focus');
  assert.match(await evaluate("document.querySelector('#confirm-body').innerText"), /settings and paired devices stay in place/);
  await click('#confirm-cancel');
  assert.equal(apiCalls.filter(route => route === 'stop_hosting').length, stopCallsBefore, 'cancelling stop must send no request');
  assert.equal(await evaluate("document.activeElement.id"), 'start-stop');
  await click('#start-stop');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'stop confirmation did not reopen');
  await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  assert.equal(apiCalls.filter(route => route === 'stop_hosting').length, stopCallsBefore, 'Escape must send no stop request');
  await click('#start-stop');
  await waitFor(() => evaluate("document.querySelector('#confirm-dialog').open"), 'stop confirmation did not open for confirmation');
  await click('#confirm-ok');
  await waitFor(() => evaluate("document.querySelector('#start-stop').disabled && document.querySelector('#start-stop').getAttribute('aria-busy') === 'true'"), 'stop operation did not expose pending state');
  assert.equal(apiCalls.filter(route => route === 'stop_hosting').length, stopCallsBefore + 1, 'confirm must send exactly one stop request');
  await waitFor(() => evaluate("document.querySelector('#start-stop').textContent === 'Start background services' && document.querySelector('#background-state').textContent.includes('stopped for this session')"), 'status polling did not confirm services stopped');
  assert.match(await evaluate("document.querySelector('#services-message').textContent"), /stopped for this session/);
  await cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 900, deviceScaleFactor: 1, mobile: false });
  assert.equal(await evaluate("getComputedStyle(document.querySelector('.route')).gridTemplateColumns.split(' ').length"), 2);

  servicesRunning = true;
  const portalHistory = {
    schema: 1,
    reported_at_unix: Math.floor(Date.now() / 1000) - 20,
    background: true,
    autostart: true
  };
  backgroundStatus = {
    asked: true,
    outcome: { kind: 'answered', background: true, autostart: true },
    last_answered: portalHistory,
    last_answered_this_session: true,
    error: null,
    history_error: null,
    flag_error: null
  };
  const desktopProofUrl = `http://127.0.0.1:${serverPort}/?desktop-proof=1#kup`;
  await cdp('Page.navigate', { url: desktopProofUrl });
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#bg-text').textContent.includes('Last desktop response (this session): start at login allowed.')"),
    'synthetic portal answer was not shown as a current-session response');
  assert.equal(await evaluate("document.querySelector('#kde-whistle-status').closest('article').hidden"), false, 'desktop transport must show the KDE job');
  assert.equal(await evaluate("document.querySelector('#phone-whistle-status').textContent"), 'Off (optional)', 'phone server state must be independent from KDE');
  assert.equal(await evaluate("document.querySelector('#kde-whistle-status').textContent"), 'Ready on this computer', 'KDE server state must be independent from the phone server');
  assert.equal(await evaluate("!document.querySelector('a[href=\"#kup\"][data-capability=desktop]').hidden"), true, 'desktop Overview must link to login settings');
  backgroundStatus = { ...backgroundStatus, outcome: null, error: 'synthetic portal transport failure' };
  await evaluate(`window.__proofBackgroundStatus=${JSON.stringify(backgroundStatus)}; refreshBackground()`);
  await waitFor(() => evaluate("document.querySelector('#bg-text').textContent.includes('earlier in this session')"),
    'a portal error after an answer was incorrectly treated as a previous-session answer');
  assert.doesNotMatch(await evaluate("document.querySelector('#bg-text').textContent"), /from an earlier session/);
  backgroundStatus = { ...backgroundStatus, outcome: null, error: null, last_answered_this_session: false };
  await cdp('Page.reload', { ignoreCache: true });
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#bg-text').textContent.includes('Last desktop response from an earlier session')"),
    'a reopened window did not identify the persisted portal response as prior-session history');
  assert.match(await evaluate("document.querySelector('#bg-text').textContent"), /Current permission is unknown/);
  assert.deepEqual(runtimeExceptions, [], `browser JavaScript exceptions: ${runtimeExceptions.join('; ')}`);
  console.log('Headless browser proof passed: token recovery race, uncertain service status, QR pairing, revocation, stop/route confirmation, and synthetic portal answer/error/reopen states.');
} catch (error) {
  console.error(error);
  process.exitCode = 1;
} finally {
  websocket?.close();
  if (browser?.pid && browser.exitCode === null && browser.signalCode === null) {
    browser.kill('SIGTERM');
    await Promise.race([browserExited, new Promise(resolve => setTimeout(resolve, 3000))]);
    if (browser.exitCode === null && browser.signalCode === null) {
      browser.kill('SIGKILL');
      await browserExited;
    }
  }
  await new Promise(resolve => server.close(resolve));
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
