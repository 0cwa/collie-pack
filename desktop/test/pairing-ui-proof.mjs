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
const offer_json_for = value => ' ' + JSON.stringify(value) + ' ';
const offerJson = (sessionId, label, intent, origin) => ' ' + JSON.stringify({
  pairing_version: 1, session_id: sessionId, intent, expires_at: Math.floor(Date.now() / 1000) + 300,
  host_label: label, ...(origin ? { provider_origin: 'https://push.example.test' } : {}),
  vapid_public_key: 'BOniQ9xHBPNY9gnQW4o-16vHqOb40pEIMifyUdFsxAgyzVkFMguxw0QrdbZcq8hRjN2zpeInRvKVPlkzABvuTnI',
  server_public_key: 'j0DFrbaPJWJK5bIU6nZ6bslNgp09e14a0bpvPiE4KF8'
}) + ' ';
const ids = ['11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222',
  '33333333-3333-4333-8333-333333333333', '44444444-4444-4444-8444-444444444444',
  '55555555-5555-4555-8555-555555555555'];
// Decode independently using Node buffers, including every byte of the routing fields.
function checkCompact(text, payload) {
  const envelope = JSON.parse(payload);
  const {
    collie_pairing_transport: version,
    offer,
    bridge_device_id: device,
    account_tag: accountTag,
    signal_provisioning_uuid: address,
    submit_url: submit
  } = envelope;
  assert.ok(version === 2 || version === 3, `unexpected transport version: ${version}`);
  const prefix = `collie-pair-${version}:`;
  assert.ok(text.startsWith(prefix), `expected ${prefix}, got ${text}`);
  assert.match(text.slice(prefix.length), /^[A-Za-z0-9_-]+$/);
  assert.ok(text.length < payload.length);
  const bytes = Buffer.from(text.slice(prefix.length), 'base64url');
  assert.equal(prefix + bytes.toString('base64url'), text);
  assert.equal(bytes[0], version);
  assert.equal(bytes[1], (device ? 1 : 0) + (offer.provider_origin ? 2 : 0) + (submit ? 4 : 0));
  assert.equal(bytes.toString('hex', 2, 18), offer.session_id.replaceAll('-', ''));
  assert.equal(bytes.readBigUInt64BE(18), BigInt(offer.expires_at));
  assert.equal(bytes.toString('base64url', 26, 91), offer.vapid_public_key);
  assert.equal(bytes.toString('base64url', 91, 123), offer.server_public_key);
  let offset = 123;
  function field(expected, width = 1) {
    const length = bytes.readUIntBE(offset, width);
    offset += width;
    assert.equal(bytes.toString('utf8', offset, offset + length), expected);
    offset += length;
  }
  if (device) {
    assert.equal(bytes.readUInt32BE(offset), device);
    offset += 4;
    if (version === 3) {
      assert.match(accountTag, /^[A-Za-z0-9_-]{22}$/);
      const tagBytes = Buffer.from(accountTag, 'base64url');
      assert.equal(tagBytes.length, 16);
      assert.equal(tagBytes.toString('base64url'), accountTag);
      assert.deepEqual(bytes.subarray(offset, offset + 16), tagBytes);
      offset += 16;
    } else {
      assert.equal(accountTag, undefined);
    }
  } else {
    assert.equal(accountTag, undefined);
    field(address);
  }
  field(offer.host_label);
  if (offer.provider_origin) field(offer.provider_origin, 2);
  if (submit) field(submit, 2);
  assert.equal(offset, bytes.length);
}
let offer;
let currentPayload;
// What the fake supervisor reports from its Signal listener for the current offer (null when offline).
let signalState = null;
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
let cancelReportsImport = false;
let expectedPairingAccount = null;
let delayPhoneLogin = false;
const apiCalls = [];
const cancelled = [];
const cancelledCreates = [];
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
  barkup: { available: true },
  remote: remote && { ...remote, route_revision: routeRevision, supervisor_instance: supervisorInstance }
}) : null;

const server = http.createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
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
      if (route === 'pairing_create') assert.equal(JSON.parse(body).accountId, expectedPairingAccount);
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
    else if (route === 'phone_login') {
      if (delayPhoneLogin) await new Promise(resolve => setTimeout(resolve, 500));
      result = { username: 'collie', password: 'synthetic-subscriber-secret' };
    }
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
    } else if (route === 'set_route') {
      const payload = JSON.parse(body);
      routeRevision++;
      remote = { public_url: payload.route.url, endpoint_policy: payload.endpointPolicy, route: payload.route,
        tls_ends: 'Your HTTPS proxy', provider: { state: 'running', responding: true } };
      result = status();
    }
    else if (route === 'logs_info') {
      const logs = [
        ['supervisor', 'supervisor.log', 'Supervisor'], ['colliesocket', 'colliesocket.log', 'CollieSocket'],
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
      const { hostLabel, intent, accountId: selectedAccount, requestId } = JSON.parse(body);
      assert.equal(hostLabel, 'Browser Pack');
      assert.match(requestId, /^[0-9a-f]{32}$/, 'pairing_create must send a random request ID');
      assert.equal(intent, selectedAccount ? 'add_receiver' : 'pair_bridge');
      assert.equal(selectedAccount, expectedPairingAccount, 'pairing_create must send the exact selected account ID');
      expectedPairingAccount = null;
      const signedOffer = offerJson(sessionId, hostLabel, intent, offerCount >= 2);
      const path = 'M' + offerCount + ' 0h1v1z';
      offer = JSON.parse(signedOffer);
      if (offerCount === 1) {
        // Signal was unreachable: Pack fell back to an offline QR that only works with Paste.
        currentPayload = signedOffer;
        signalState = null;
        result = { offer_json: signedOffer, payload_json: currentPayload, offer, size: 21, path, transport: 'offline', signal_error: 'signal_unavailable' };
      } else {
        // The pinned listen-signal qr_payload, passed through unchanged.
        currentPayload = intent === 'add_receiver'
          ? '{"collie_pairing_transport":3,"bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"AAECAwQFBgcICQoLDA0ODw","offer":' + signedOffer + '}'
          : '{"collie_pairing_transport":2,"signal_provisioning_uuid":"address-' + offerCount + '-1","offer":' + signedOffer + '}';
        signalState = { offer_seq: 1, payload_json: currentPayload, size: 21, path, rejected: null, rejected_seq: 0, error: null, finished: false };
        result = { offer_json: signedOffer, payload_json: currentPayload, offer, size: 21, path, transport: 'signal', signal: { ...signalState },
          ...(intent === 'add_receiver' ? { bridge_device_id: 2 } : {}) };
      }
    } else if (route === 'pairing_status') {
      const consumed = consumedSession === offer.session_id;
      result = { ...offer, state: cancelled.includes(offer.session_id) ? 'cancelled' : consumed ? 'consumed' : 'active' };
      if (consumed) result.enrollment = offer.intent === 'add_receiver' ? linked : primary;
      if (signalState) result.signal = { ...signalState };
    } else if (route === 'pairing_cancel' && JSON.parse(body).requestId) {
      // A page that leaves while its create still runs cancels it by request ID.
      const { requestId } = JSON.parse(body);
      cancelledCreates.push(requestId);
      result = { request_id: requestId, state: 'not_active' };
    } else if (route === 'pairing_cancel') {
      const { sessionId } = JSON.parse(body);
      assert.equal(sessionId, offer.session_id);
      if (delayPairingCancel) await new Promise(resolve => setTimeout(resolve, 500));
      if (cancelReportsImport) {
        // Signal delivered the request just before the cancel; the supervisor reports the import.
        cancelReportsImport = false;
        consumedSession = offer.session_id;
        linkedPaired = true;
        if (signalState) signalState.finished = true;
        result = { session_id: sessionId, state: 'consumed', enrollment: linked };
      } else {
        cancelled.push(sessionId);
        result = { ...offer, state: 'cancelled' };
      }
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
  const allowed = new Set(['index.html', 'shared.js', 'i18n.js', 'app.js', 'style.css', 'assets/collie-icon.png',
    'assets/manrope.ttf', 'assets/sora.ttf']);
  if (!allowed.has(file) && !/^i18n\/[\w-]+\.json$/.test(file)) { res.writeHead(404); return res.end(); }
  let contents = await readFile(path.join(root, 'desktop/ui', file));
  if (file === 'index.html' && requestUrl.searchParams.has('desktop-proof')) {
    const clean = requestUrl.searchParams.get('desktop-proof') === 'clean';
    const syntheticStatus = JSON.stringify({ ...status(), local_provider_enabled: !clean,
      barkup: clean ? { available: true, enabled: false, phone: false, tunnel: false, service: null } : {
        available: true, enabled: true, phone: true, service: { responding: true, pid: 123 }, data_dir: '/example/backups' } });
    const syntheticBackground = JSON.stringify(backgroundStatus);
    const phones = ['linked', 'unlinked'].map((state, index) => ({
      account_id: '11111111-1111-4111-8111-111111111111',
      receiver_id: '22222222-2222-4222-8222-22222222222' + index,
      product: 'collieim-android', installation_id: '33333333-3333-4333-8333-33333333333' + index,
      enrollment_generation: 1, unlinked: state === 'unlinked', messaging_active: !index, reachability: index ? 'armed' : 'unsupported',
      erase_allowed: Boolean(index), erase_after_unlink_consented: Boolean(index)
    }));
    const at = Math.floor(Date.now() / 1000);
    const remotePhone = (index, more) => ({
      installation_id: ids[index], product: 'collieim-android-trailblazer', label: '', state: 'approved', generation: 1,
      fingerprint: '89AB-CDEF-0123-4567-89AB-CDEF', lock_allowed: true, erase_allowed: true, signal_linked: true,
      address_gone: false, commands: [], ...more
    });
    const remotePhones = [
      remotePhone(0, { label: 'New phone', state: 'waiting' }),
      remotePhone(1, { label: 'Lost phone', signal_linked: false, commands: [{
        command_id: ids[4], action: 'erase', until_cancelled: true, state: 'sent', last_sent_at: at - 60
      }] }),
      remotePhone(2, { lock_allowed: false })
    ];
    const prelude = `<script>window.__proofBackgroundStatus=${syntheticBackground};window.__proofStatus=${syntheticStatus};window.__TAURI__={core:{invoke:async(command,args)=>{if(command==='recovery_targets')return ${JSON.stringify(phones)};if(command==='recovery_endpoint')return null;if(command.startsWith('remote_')){(window.remoteCalls??=[]).push([command,args]);if(command==='remote_phones')return window.remotePhonesFixture??${JSON.stringify(remotePhones)};if(command==='remote_add_phone')return {code:'c3ludGhldGljLXB1YmxpYy1rZXktZm9yLXRoZS10ZXN0',fingerprint:'0123-4567-89AB-CDEF-0123-4567',size:32,path:'M1 1h30v30h-30z'};return {}}if(command==='recovery_key_info')return {public_key:'Synthetic public key',fingerprint:'Example fingerprint'};if(command==='supervisor_status')return window.__proofStatus;if(command==='set_barkup'){window.lastBackup=args;Object.assign(window.__proofStatus.barkup,args,{service:args.enabled?{responding:true,pid:123}:null});return window.__proofStatus}if(command==='background_status')return window.__proofBackgroundStatus;if(command==='barkup_phone_pair'){await new Promise(resolve=>window.finishPhoneQr=resolve);return {size:32,path:'M1 1h1v1h-1z',expires_at:new Date(Date.now()+600000).toISOString()}}if(command==='barkup_pair_create')return {token:'fixture-only',expires_at:new Date(Date.now()+600000).toISOString()};if(command==='kup_status')return {state:'not_running'};throw new Error('synthetic desktop fixture has no '+command+' response')}}};</script>`;
    contents = contents.toString('utf8').replace('<script src="i18n.js"></script>', `${prelude}<script src="i18n.js"></script>`);
  }
  const type = file.endsWith('.js') ? 'text/javascript'
    : file.endsWith('.json') ? 'application/json' : file.endsWith('.css') ? 'text/css'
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
  async function screenshot(name) {
    if (!process.env.PACK_UI_SCREENSHOTS) return;
    await evaluate('document.fonts.ready.then(() => window.scrollTo(0, 0))');
    const { cssContentSize: clip } = await cdp('Page.getLayoutMetrics');
    const { data } = await cdp('Page.captureScreenshot', { captureBeyondViewport: true, clip: { ...clip, scale: 1 } });
    await writeFile(path.join(scratch, name + '.png'), Buffer.from(data, 'base64'));
  }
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
  // A new desktop install can back up directly, with no notification account or public route.
  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/?desktop-proof=clean#hosting` });
  await waitFor(() => evaluate("document.readyState === 'complete' && window.__proofStatus && !$('barkup-phone').disabled"), 'phone backup was not offered');
  assert.equal(await evaluate("[...document.querySelectorAll('#hosting article button, #hosting article a')].find(el => el.getClientRects().length)?.id"), 'barkup-phone');
  assert.deepEqual(await evaluate("[hosting.devices, hosting.remote, hosting.barkup.enabled, $('barkup-access').hidden]"), [[], null, false, true]);
  await screenshot('backup-first-run');
  await cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 900, deviceScaleFactor: 1, mobile: false });
  assert.equal(await evaluate("document.documentElement.scrollWidth <= innerWidth && $('barkup-phone').getBoundingClientRect().bottom <= innerHeight"), true);
  await screenshot('backup-first-run-narrow');
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await evaluate("$('barkup-phone').click()");
  await waitFor(() => evaluate("!$('barkup-phone').disabled && $('barkup-phone').textContent === 'Pair a phone'"), 'private access did not start');
  assert.deepEqual(await evaluate("window.lastBackup"), { enabled: true, phone: true, tunnel: false });
  await evaluate("$('barkup-phone').click(); window.finishPhoneQr()");
  await waitFor(() => evaluate("!$('barkup-phone-box').hidden && !!$('barkup-qr').querySelector('path')"), 'missing backup QR');
  assert.match(await evaluate("$('barkup-phone-box').innerText"), /Settings → Backups → Back up to my computer → Scan QR code.*Pair and enable.*recovery key.*Back up now/s);
  await evaluate("$('barkup-phone').click()");
  assert.deepEqual(await evaluate("[$('barkup-qr').childElementCount, $('barkup-phone-box').hidden, $('barkup-tunnel').checked, hosting.devices, hosting.barkup.phone]"),
    [0, true, false, [], true], 'hiding the code changed private access or left the code visible');
  await screenshot('backup-configured');
  await evaluate("document.querySelector('.barkup-service details').open = true");
  assert.match(await evaluate("document.querySelector('.barkup-service').innerText"), /same backup folder.*Restore on-device backup → Restore from computer/s);

  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/#hosting` });
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#pair-new')?.disabled"), 'Pair phone was available before sign-in');
  await waitFor(() => evaluate("document.querySelector('header img').naturalWidth > 0"), 'Pack icon did not load');
  assert.equal(await evaluate("document.querySelector('#molly-panel').hidden"), true);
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
  // The slow reply keeps the retried check in flight: the earlier rejection must not still be showing.
  assert.deepEqual(await evaluate("document.querySelector('#web-sign-in').click(); document.querySelector('#web-token-input').value='delayed-token'; document.querySelector('#web-auth-form').requestSubmit(); [document.querySelector('#background-state').textContent, document.querySelector('#start-stop').hidden]"),
    ['Checking background services…', true], 'a pending retry kept the old rejection or offered service controls for an unverified token');
  // Only the rejected sign-in itself updates the form; the 2 s status tick would fix #background-state alone.
  await waitFor(() => evaluate("document.querySelector('#web-auth-error').textContent.includes('token was rejected')"),
    'a rejected token left the sign-in form pending');
  assert.deepEqual(await evaluate("[document.querySelector('#web-token-input').value, document.querySelector('#background-state').textContent.includes('token was rejected'),"
    + " document.querySelector('#pair-new').disabled, sessionStorage.getItem('collie-pack-token'), document.querySelector('#web-auth').hidden]"),
    ['', true, true, null, false], 'an invalid token did not show a recovery message and keep pairing unavailable');
  dialog = null;
  await evaluate(`document.querySelector('#web-token-input').value=${JSON.stringify(token)}; document.querySelector('#web-auth-form').requestSubmit()`);
  await waitFor(() => evaluate("document.querySelector('#web-auth').hidden && document.querySelector('#web-sign-in').hidden"), 'web sign-in did not allow retry after an invalid token');
  await waitFor(() => evaluate("!document.querySelector('#setup-cta').hidden"), 'verified unpaired status did not offer guided setup');
  assert.equal(await evaluate("[...document.querySelectorAll('nav a')].slice(0,3).map(a => a.hash).join(',')"), '#hosting,#enroll,#remote');
  assert.equal(await evaluate("document.querySelector('#setup-cta a').hash"), '#enroll/add');
  assert.equal(await evaluate("document.querySelector('.barkup-service').hidden"), true);
  assert.match(await evaluate("document.querySelector('#barkup-title').textContent"), /Experimental/);
  assert.equal(await evaluate("$('use-molly').hidden && !document.querySelector('.mirror-open').getClientRects().length"), true);
  await screenshot('first-run');
  await evaluate("document.querySelector('#start-phone-setup').click()");
  await waitFor(() => evaluate("location.hash === '#setup/pushes' && !document.querySelector('#setup-panel-pushes').hidden"), 'phone setup did not open on its push server step');
  assert.equal(await evaluate("document.activeElement.id"), 'setup-pushes-title', 'setup navigation should focus the active step heading');
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), true, 'external branch must require an explicit provider choice');
  await evaluate("document.querySelector('#setup-provider-external').click()");
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false);
  await evaluate("document.querySelector('#setup-next').click()");
  await waitFor(() => evaluate("location.hash === '#setup/ntfy' && !document.querySelector('#setup-panel-ntfy').hidden"), 'ntfy step was not URL-addressable');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-external').hidden"), false);
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false, 'external distributors like Sunup or Cheogram do not require a custom URL');
  await evaluate("document.querySelector('#setup-external-url').value='http://not-https.example.test'; document.querySelector('#setup-external-url').dispatchEvent(new Event('input'))");
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), true, 'non-empty external server URL must be HTTPS');
  await evaluate("document.querySelector('#setup-external-url').value='https://ntfy.example.test'; document.querySelector('#setup-external-url').dispatchEvent(new Event('input'))");
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false);
  await evaluate("document.querySelector('#setup-next').click()");
  await waitFor(() => evaluate("location.hash === '#setup/pair' && !document.querySelector('#setup-panel-pair').hidden"), 'pair step was not URL-addressable');
  assert.match(await evaluate("document.querySelector('#setup-panel-pair').innerText"), /CollieSocket as a linked device.*trust the computer running Pack.*CollieSocket encrypts notifications.*push server/s);
  assert.match(await evaluate("document.querySelector('#pair-fallback').textContent"), /Share pairing request/);
  await evaluate("location.hash='#setup/test'");
  await waitFor(() => evaluate("!document.querySelector('#setup-recovery').hidden && document.querySelector('#setup-recovery-text').textContent.includes('Pair Collie IM')"), 'direct test step did not explain its pairing prerequisite');
  await evaluate("history.back()");
  await waitFor(() => evaluate("location.hash === '#setup/pair' && !document.querySelector('#setup-panel-pair').hidden"), 'browser Back did not restore the current setup step');
  await evaluate("location.hash='#setup/ntfy'; location.reload()");
  await waitFor(() => evaluate("document.readyState === 'complete' && !document.querySelector('#setup-recovery').hidden"), 'refresh did not recover a direct setup hash');
  await waitFor(() => evaluate("document.querySelector('#setup-recovery-text').textContent.includes('Choose an allowed push server in step 1')"), 'a transient provider choice was incorrectly persisted across refresh');
  await evaluate("document.querySelector('nav a[href=\"#hosting\"]').click()");
  remote = { public_url: 'https://push.example.test', endpoint_policy: 'self_hosted_only', active: false,
    route: { kind: 'url', url: 'https://push.example.test' }, tls_ends: 'Your HTTPS proxy', provider: { state: 'stopped', responding: false } };
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelector('#start-phone-setup').textContent === 'Recover phone setup'"), 'an unavailable saved route did not lead to recovery first');
  remote = { ...remote, active: true, provider: { state: 'running', responding: true } };
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelector('#start-phone-setup').textContent === 'Continue phone setup' && document.querySelector('#start-phone-setup').hash === '#setup/ntfy'"), 'a ready saved route did not continue at the ntfy step');
  remote = null;
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("document.querySelector('#start-phone-setup').textContent === 'Set up phone notifications'"), 'clearing the temporary fixture did not restore first-run setup');
  remote = { public_url: 'https://push.example.test', endpoint_policy: 'allow_external', active: true,
    route: { kind: 'url', url: 'https://push.example.test' }, tls_ends: 'Your HTTPS proxy', provider: { state: 'running', responding: true } };
  const routeBeforeExternalSetup = JSON.stringify(remote);
  const routeWritesBeforeExternalSetup = apiCalls.filter(route => route === 'set_route').length;
  await evaluate('refreshHosting({force:true})');
  await click('#start-phone-setup');
  await waitFor(() => evaluate("location.hash === '#setup/ntfy' && !document.querySelector('#setup-panel-ntfy').hidden"), 'a ready Pack server did not continue at ntfy');
  assert.equal(await evaluate("document.querySelector('#setup-provider-managed').checked"), true, 'a ready Pack server should be the initial selected provider');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-managed').hidden"), false);
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-external').hidden"), true);
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false, 'Pack credentials should allow continuing without an external URL');
  await evaluate("location.hash='#setup/pushes'");
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-pushes').hidden"), 'provider choices were not shown');
  await evaluate("document.querySelector('#setup-provider-external').click()");
  assert.equal(await evaluate("document.querySelector('#setup-provider-external').checked && !document.querySelector('#setup-provider-managed').checked"), true, 'provider choices must be mutually exclusive');
  await click('#setup-next');
  await waitFor(() => evaluate("location.hash === '#setup/ntfy' && !document.querySelector('#setup-panel-ntfy').hidden"), 'external provider choice did not open ntfy');
  assert.equal(apiCalls.filter(route => route === 'set_route').length, routeWritesBeforeExternalSetup,
    'choosing an external ntfy provider must not rewrite Pack’s hosted Whistle route');
  assert.equal(JSON.stringify(remote), routeBeforeExternalSetup,
    'external provider selection must preserve the saved Pack route URL and endpoint policy');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-managed').hidden"), true, 'external selection must hide Pack credentials');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-external').hidden"), false, 'external selection must show its URL and credential instructions');
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false, 'external selection must allow continuing without a custom URL');
  await evaluate("document.querySelector('#setup-external-url').value='http://not-https.example.test'; document.querySelector('#setup-external-url').dispatchEvent(new Event('input'))");
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), true, 'non-empty external selection URL must be HTTPS');
  await evaluate("document.querySelector('#setup-external-url').value='https://ntfy.example.test'; document.querySelector('#setup-external-url').dispatchEvent(new Event('input'))");
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false);
  await evaluate("location.hash='#setup/pushes'; document.querySelector('#setup-provider-managed').click()");
  await click('#setup-next');
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-ntfy').hidden"), 'Pack provider choice did not return to managed ntfy instructions');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-managed').hidden"), false);
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-external').hidden"), true);
  assert.equal(await evaluate("document.querySelector('#setup-next').disabled"), false, 'managed setup must not depend on the external URL field');
  remote = null;
  await evaluate('setupProviderChoice = null');
  await evaluate('refreshHosting({force:true})');
  await evaluate("document.querySelector('nav a[href=\"#hosting\"]').click()");
  await waitFor(() => evaluate("!document.querySelector('#hosting').hidden"), 'Overview did not return after setup recovery');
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
  assert.ok(await evaluate("document.activeElement.id === 'add-account' && getComputedStyle(document.activeElement).outlineStyle === 'solid'"));
  await click('#add-account');
  await waitFor(() => evaluate("location.hash === '#enroll/add' && !document.querySelector('#pair-page').hidden"), 'account page did not open');
  assert.match(await evaluate("document.querySelector('#pair-intro').innerText"), /primary phone/);
  assert.equal(await evaluate("document.querySelector('#pair-new').textContent"), 'Show account QR');
  assert.equal(await evaluate("document.querySelector('#enroll input[type=file]')"), null, 'account pairing never asks for a file');
  assert.equal(await evaluate("!!document.querySelector('#account-home[hidden] #recovery-key-panel[data-capability=desktop]')"), true);
  assert.equal(await evaluate("document.querySelector('#pair-page input[type=file], #manual-setup, #pair-host-label, #pair-consent, #pair-offer-json, #pair-receipt')"), null);
  assert.equal(await evaluate("!document.querySelector('.add-linked')"), true);
  assert.equal(await evaluate("document.querySelector('#pair-fallback').hidden"), true);

  async function click(selector) {
    await evaluate('document.querySelector(' + JSON.stringify(selector) + ').click()');
  }
  async function showQr(number, button = '#pair-new') {
    await click(button);
    await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M" + number + " 0h1v1z'"), 'QR was not rendered');
    assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Primary phone');
    assert.match(await evaluate("document.querySelector('#pair-countdown').textContent"), /^(?:5:00|4:\d\d)$/);
  }
  // The phone scans the Signal QR and its request arrives through the fake listen-signal.
  async function submitQr(intent, { slowRecord = false } = {}) {
    const wrapper = JSON.parse(currentPayload);
    assert.equal(wrapper.collie_pairing_transport, 2);
    assert.equal(wrapper.offer.intent, intent);
    assert.equal(wrapper.submit_url, undefined, 'the default transport must not advertise a local listener');
    if (intent === 'add_receiver') assert.deepEqual([wrapper.bridge_device_id, wrapper.signal_bridge_submit], [2, true]);
    else assert.match(wrapper.signal_provisioning_uuid, /^address-\d+-\d+$/);
    assert.match(await evaluate("document.querySelector('#pair-route-help').textContent"), /through Signal/);
    consumedSession = offer.session_id;
    if (intent === 'add_receiver') linkedPaired = true;
    else primaryPaired = true;
    if (slowRecord) {
      // Pack has not finished recording the enrollment yet: the page must wait for it.
      await new Promise(resolve => setTimeout(resolve, 2500));
      assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), false, 'a consumed QR must wait until Pack records the Signal enrollment');
    }
    signalState.finished = true;
    const result = intent === 'add_receiver' ? 'Linked device paired' : 'Phone paired';
    await waitFor(() => evaluate(`document.querySelector('#pair-result').textContent.includes(${JSON.stringify(result)})`), 'consumed QR did not show a result');
    assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true);
  }
  nextPairingError = { route: 'pairing_create', error: 'unexpected diagnostic mentioning invalid_enrollment' };
  await click('#pair-new');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.includes('could not confirm whether it created a QR')"), 'an uncertain QR creation result did not explain how to recover');
  assert.doesNotMatch(await evaluate("document.querySelector('#pair-msg').textContent"), /invalid_enrollment|diagnostic/);
  await evaluate("location.hash='#setup/pushes'");
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-pushes').hidden"), 'guided pairing did not return to the push server step');
  await evaluate("document.querySelector('#setup-provider-external').click()");
  await click('#setup-next');
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-ntfy').hidden"), 'guided pairing did not show external ntfy setup');
  await evaluate("document.querySelector('#setup-external-url').value='https://ntfy.example.test'; document.querySelector('#setup-external-url').dispatchEvent(new Event('input'))");
  await click('#setup-next');
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-pair').hidden"), 'guided pairing step did not open');
  assert.equal(await evaluate("document.querySelector('#setup-pair-external-url-value').textContent"), 'https://ntfy.example.test');
  await showQr(1);
  assert.match(await evaluate("document.querySelector('#pair-route-help').textContent"), /Pack could not reach Signal.*Share pairing request/);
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
  await waitFor(() => evaluate("!document.querySelector('#setup-next').disabled && !document.querySelector('#pair-result').hidden"), 'guided paste acceptance did not preserve its receipt and enable the next step');
  await click('#setup-next');
  await waitFor(() => evaluate("location.hash === '#setup/test' && !document.querySelector('#setup-panel-test').hidden"), 'accepted guided pairing did not continue to the test step');
  assert.match(await evaluate("document.querySelector('#setup-observed-state').textContent"), /Pack reports an authorized device.*does not confirm/);
  assert.match(await evaluate("document.querySelector('#setup-panel-test').innerText"), /Test my push.*Pack cannot observe whether the phone received the test/s);
  await click('#setup-panel-test a[href="#hosting"]');
  await waitFor(() => evaluate("location.hash === '#hosting' && !document.querySelector('#paired-help').hidden"), 'Done did not return the paired user to Overview');
  await click('nav a[href="#enroll"]');
  await waitFor(() => evaluate("!document.querySelector('#enroll').hidden"), 'Devices did not reopen after guided setup');
  primaryPaired = false;
  linkedPaired = false;
  await evaluate('refreshHosting({force:true})');
  await evaluate("setupProviderChoice='external'; location.hash='#setup/pushes'");
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-pushes').hidden"), 'second guided pairing did not open its provider step');
  await click('#setup-next');
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-ntfy').hidden"), 'second guided pairing did not open ntfy setup');
  await click('#setup-next');
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-pair').hidden"), 'second guided pairing did not open its pairing step');
  await showQr(2);
  await submitQr('pair_bridge');
  await waitFor(() => evaluate("!document.querySelector('#setup-next').disabled && !document.querySelector('#pair-result').hidden"), 'guided QR acceptance did not preserve its receipt and enable the next step');
  await click('#setup-next');
  await waitFor(() => evaluate("location.hash === '#setup/test' && !document.querySelector('#setup-panel-test').hidden"), 'guided QR acceptance did not continue to Test my push');
  assert.match(await evaluate("document.querySelector('#setup-panel-test').innerText"), /Test my push.*Pack cannot observe whether the phone received the test/s);
  await click('#setup-panel-test a[href="#hosting"]');
  await waitFor(() => evaluate("location.hash === '#hosting' && !document.querySelector('#paired-help').hidden"), 'guided QR Done did not return to Overview');
  await click('nav a[href="#enroll"]');
  await waitFor(() => evaluate("!document.querySelector('#enroll').hidden"), 'Devices did not reopen after guided QR pairing');

  await click('#add-account');
  await waitFor(() => evaluate("!document.querySelector('#pair-page').hidden"), 'Add account did not reopen');
  assert.equal(await evaluate("document.querySelector('#pair-result').hidden"), true, 'a previous pairing result leaked into Add account');
  await screenshot('add-account');
  await showQr(3);
  await evaluate("window.copied=[]; Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText: async text => window.copied.push(text)}})");
  await screenshot('copy-offer');
  await click('#pair-copy');
  await evaluate("window.realInvoke = invoke; invoke = async (command, args) => command === 'pairing_status' ? {state:'cancelled'} : window.realInvoke(command,args); $('confirm-ok').click(); queueMicrotask(() => { invoke = window.realInvoke; })");
  await waitFor(() => evaluate("$('pair-copy-status').innerText.includes('verify')"), 'cancelled offer was not rejected');
  assert.equal(await evaluate('window.copied.length'), 0);
  await click('#pair-copy');
  await click('#confirm-cancel');
  assert.equal(await evaluate('window.copied.length'), 0);
  await click('#pair-copy');
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /CollieSocket or MollySocket\. Scan this QR code or choose “Copy pairing offer” below and paste it in Collie IM, then tap Pair/);
  assert.match(await evaluate("document.querySelector('#pair-provider').textContent"), /https:\/\/push\.example\.test/);
  assert.equal(await evaluate("document.querySelector('#pair-fallback').hidden"), false, 'Paste must stay available while Signal is listening');
  // Signal rotates the provisioning address about every 90 seconds: draw each new QR.
  currentPayload = currentPayload.replace('address-3-1', 'address-3-2');
  Object.assign(signalState, { offer_seq: 2, payload_json: currentPayload, path: 'M3 1h1v1z' });
  await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M3 1h1v1z'"), 'a rotated Signal QR was not redrawn');
  if (await evaluate("$('confirm-dialog').open")) await click('#confirm-ok');
  assert.equal(await evaluate('window.copied.length'), 0, 'rotation must invalidate clipboard consent');
  await click('#pair-copy');
  await click('#confirm-ok');
  await waitFor(() => evaluate("window.copied.length === 1"), 'active offer was not copied');
  checkCompact(await evaluate("window.copied.pop()"), currentPayload);
  const extended = {...JSON.parse(currentPayload), submit_url: 'https://example.test/' + 'a'.repeat(260),
    offer: {...offer, host_label: 'München 🐾', expires_at: Number.MAX_SAFE_INTEGER}};
  checkCompact(await evaluate('clipboardOffer(' + JSON.stringify(JSON.stringify(extended)) + ')'), JSON.stringify(extended));
  delete extended.offer.provider_origin;
  delete extended.submit_url;
  checkCompact(await evaluate('clipboardOffer(' + JSON.stringify(JSON.stringify(extended)) + ')'), JSON.stringify(extended));
  // A rejected request keeps the session open and explains the fix.
  Object.assign(signalState, { rejected: 'invalid_endpoint', rejected_seq: 1 });
  await waitFor(() => evaluate("document.querySelector('#pair-result').textContent.includes('rejected a pairing request that arrived through Signal')"), 'a Signal rejection was not shown');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /still active.*push server address/);
  assert.doesNotMatch(await evaluate("document.querySelector('#pair-result').textContent"), /invalid_endpoint/);
  assert.equal(await evaluate("!document.querySelector('#pair-box').hidden && !document.querySelector('#pair-fallback').hidden"), true, 'a rejection must keep the QR and Paste');
  // A request for another (older) session is only a rejection: the current QR stays.
  Object.assign(signalState, { rejected: 'invalid_session', rejected_seq: 2 });
  await waitFor(() => evaluate("document.querySelector('#pair-result').textContent.includes('different or older QR')"), 'an invalid_session rejection was not explained');
  assert.equal(await evaluate("!document.querySelector('#pair-box').hidden && document.querySelector('#pair-qr path').getAttribute('d') === 'M3 1h1v1z'"), true, 'an invalid_session rejection must keep the current QR');
  await submitQr('pair_bridge', { slowRecord: true });
  await waitFor(() => evaluate("document.querySelector('#setup-cta').hidden && !document.querySelector('#paired-help').hidden"), 'a verified paired user did not get device-management and delivery-test help');
  await waitFor(() => evaluate("!!document.querySelector('.add-linked')"), 'linked pairing did not become available');
  await showQr(4);
  await evaluate("navigator.clipboard.write = async ([item]) => window.copied.push(await (await item.getType('text/plain')).text())");
  // Signal stops while the session is still active: show the offline QR and keep Paste usable.
  Object.assign(signalState, { error: 'signal_unavailable', finished: true, offer_seq: 2, payload_json: offer_json_for(offer), path: 'M4 9h1v1z' });
  await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M4 9h1v1z' && document.querySelector('#pair-route-help').textContent.includes('Pack could not reach Signal')"), 'losing Signal did not switch to the offline QR');
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /Signal delivery stopped.*Share pairing request/);
  assert.equal(await evaluate("!document.querySelector('#pair-fallback').hidden && !document.querySelector('#pair-request').disabled"), true, 'Paste must stay usable after signal_unavailable');
  await click('#pair-copy');
  await click('#confirm-ok');
  await waitFor(() => evaluate("window.copied.length === 1"), 'offline offer was not copied');
  assert.equal(await evaluate("window.copied.pop() === " + JSON.stringify(signalState.payload_json)), true);
  nextPairingError = { route: 'pairing_cancel', error: 'temporary failure' };
  await click('#pair-cancel');
  await waitFor(() => evaluate("!pairingBusy && $('pair-copy').hidden && !pairingPayload"), 'uncertain cancellation left copying enabled');
  await waitFor(() => evaluate("!$('pair-copy').hidden && pairingPayload === " + JSON.stringify(signalState.payload_json)), 'verified unchanged offer did not restore copying');
  await click('#pair-copy');
  assert.equal(await evaluate("$('confirm-dialog').open && !window.copied.length"), true);
  await click('#confirm-ok');
  await waitFor(() => evaluate("window.copied.length === 1"), 'reverified offer could not be copied');
  assert.equal(await evaluate("window.copied.pop() === " + JSON.stringify(signalState.payload_json)), true);
  nextPairingError = { route: 'pairing_cancel', error: 'session_expired' };
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.startsWith('This QR expired.')"), 'expired QR did not show a recovery action');
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.includes('cancelled')"), 're-pair was not cancelled');
  assert.deepEqual(cancelled, [ids[3]]);
  assert.equal(await evaluate("$('pair-copy').hidden && pairingPayload === null"), true);
  assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true);

  await click('#pair-page a');
  await waitFor(() => evaluate("!document.querySelector('#account-home').hidden"), 'account list did not open');
  await click('.add-linked');
  await waitFor(() => evaluate("!!selectedAccount"), 'single account did not open');
  expectedPairingAccount = accountId;
  nextPairingError = { route: 'pairing_create', error: 'invalid_enrollment' };
  await click('#pair-new');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').innerText.includes('primary phone')"), 'single-account request did not explain using the primary phone');
  expectedPairingAccount = null;
  const accountTwo = 'cccccccc-cccc-4ccc-8ccc-cccccccccccc';
  const accountThree = 'dddddddd-dddd-4ddd-8ddd-dddddddddddd';
  extraDevices = [
    { ...primary, account_id: accountTwo, device_id: 3, label: 'Work phone' },
    { ...primary, account_id: accountThree, device_id: 4, label: 'Work phone' }
  ];
  await evaluate('refreshHosting({force:true})');
  await click('#pair-page a');
  await waitFor(() => evaluate("!document.querySelector('#account-home').hidden && document.querySelectorAll('.add-linked').length === 3"), 'eligible accounts were not shown');
  const duplicateLabels = await evaluate("[...document.querySelectorAll('.account-header h3')].map(node => node.textContent)");
  assert.equal(await evaluate("deviceBaseTitle({is_primary:true,label:'Browser Pack',instance:'default'})"), 'Primary phone');
  assert.equal(await evaluate("deviceBaseTitle({is_primary:false,label:'default'})"), 'Linked device');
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
  await click('.account-card:nth-child(2) .add-linked');
  await waitFor(() => evaluate("location.hash.startsWith('#enroll/linked/') && !!selectedAccount"), 'linked-device page did not open');
  extraDevices[0].label = 'Personal phone';
  await evaluate('refreshHosting({force:true})');
  assert.equal(await evaluate("selectedAccount"), accountTwo);
  assert.match(await evaluate("document.querySelector('#pair-intro').innerText"), /Personal phone/);
  await screenshot('add-linked-device');
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M8 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  delayPairingCancel = true;
  const cancelsBeforeMissingAccount = apiCalls.filter(route => route === 'pairing_cancel').length;
  const createsBeforeMissingAccount = apiCalls.filter(route => route === 'pairing_create').length;
  await click('#pair-new');
  await waitFor(() => apiCalls.filter(route => route === 'pairing_cancel').length > cancelsBeforeMissingAccount && evaluate("document.querySelector('#pair-new').disabled"), 'existing offer was not retired before re-creating a QR');
  extraDevices = [extraDevices[1]];
  delayPairingCancel = false;
  await waitFor(() => evaluate("document.querySelector('#pair-new').disabled && document.querySelector('#pair-msg').textContent.includes('no longer eligible')"), 'a disappeared account was not rejected after cancellation');
  assert.equal(apiCalls.filter(route => route === 'pairing_create').length, createsBeforeMissingAccount, 'Pack must not create a linked offer for a disappeared account');
  extraDevices = [
    { ...primary, account_id: accountTwo, device_id: 3, label: 'Personal phone' },
    { ...primary, account_id: accountThree, device_id: 4, label: 'Work phone' }
  ];
  await evaluate('refreshHosting({force:true})');
  await waitFor(() => evaluate("!document.querySelector('#pair-new').disabled"), 'eligible account was not restored');
  expectedPairingAccount = accountTwo;
  delayPairingCreate = true;
  await click('#pair-new');
  await waitFor(() => apiCalls.filter(route => route === 'pairing_create').length === createsBeforeMissingAccount + 1 && evaluate("document.querySelector('#pair-new').disabled"), 'account selection was not disabled during QR creation');
  await waitFor(() => evaluate("document.querySelector('#pair-qr path')?.getAttribute('d') === 'M5 0h1v1z'"), 'linked QR creation did not finish');
  assert.equal(await evaluate("document.querySelector('#pair-host').textContent"), 'Linked device');
  assert.match(await evaluate("document.querySelector('#pair-countdown').textContent"), /^(?:5:00|4:\d\d)$/);
  delayPairingCreate = false;
  assert.match(await evaluate("document.querySelector('#pair-msg').textContent"), /CollieSocket or MollySocket\. Scan this QR code or choose “Copy pairing offer” below and paste it in Collie IM, then tap Add device/);
  assert.equal(await evaluate("document.querySelector('#pair-new').innerText"), 'New linked-device QR');
  await click('#pair-copy');
  await click('#confirm-ok');
  await waitFor(() => evaluate("window.copied.length === 1"), 'linked offer was not copied');
  const linkedCompact = await evaluate("window.copied.pop()");
  assert.match(linkedCompact, /^collie-pair-3:/);
  checkCompact(linkedCompact, currentPayload);
  // Check transport 2 add_receiver compatibility and transport 3 pair_bridge without account_tag.
  const linkedV2 = { ...JSON.parse(currentPayload), collie_pairing_transport: 2 };
  delete linkedV2.account_tag;
  const linkedV2Compact = await evaluate('clipboardOffer(' + JSON.stringify(JSON.stringify(linkedV2)) + ')');
  assert.match(linkedV2Compact, /^collie-pair-2:/);
  checkCompact(linkedV2Compact, JSON.stringify(linkedV2));
  const primaryV3 = {
    collie_pairing_transport: 3,
    signal_provisioning_uuid: 'address-v3-1',
    offer: { ...offer, intent: 'pair_bridge' }
  };
  const primaryV3Compact = await evaluate('clipboardOffer(' + JSON.stringify(JSON.stringify(primaryV3)) + ')');
  assert.match(primaryV3Compact, /^collie-pair-3:/);
  checkCompact(primaryV3Compact, JSON.stringify(primaryV3));
  for (const invalidPayload of [
    // Transport 3 add_receiver missing account_tag.
    { ...linkedV2, collie_pairing_transport: 3 },
    // Transport 3 add_receiver with padded, wrong-length, or non-canonical account_tag.
    { ...JSON.parse(currentPayload), account_tag: 'AAECAwQFBgcICQoLDA0O==' },
    { ...JSON.parse(currentPayload), account_tag: 'AAECAwQFBgcICQoLDA0OD' },
    { ...JSON.parse(currentPayload), account_tag: 'AAECAwQFBgcICQoLDA0ODx' },
    // Transport 3 pair_bridge with forbidden account_tag.
    { ...primaryV3, account_tag: 'AAECAwQFBgcICQoLDA0ODw' },
    // Transport 2 add_receiver with forbidden account_tag.
    { ...linkedV2, account_tag: 'AAECAwQFBgcICQoLDA0ODw' }
  ]) {
    const threw = await evaluate(`(() => { try { clipboardOffer(${JSON.stringify(JSON.stringify(invalidPayload))}); return false; } catch { return true; } })()`);
    assert.equal(threw, true, 'clipboardOffer accepted invalid payload: ' + JSON.stringify(invalidPayload));
  }
  Object.assign(signalState, { rejected: 'invalid_enrollment', rejected_seq: 1 });
  await waitFor(() => evaluate("document.querySelector('#pair-result').innerText.includes('different account')"), 'missing wrong-account recovery');
  // Cancel loses the race to a Signal import: show the pairing instead of "cancelled".
  cancelReportsImport = true;
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-result').textContent.includes('Linked device paired')"), 'a cancel that found an imported device did not report the pairing');
  assert.doesNotMatch(await evaluate("document.querySelector('#pair-msg').textContent"), /cancelled/);
  assert.equal(await evaluate("document.querySelector('#pair-box').hidden"), true);
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /Encrypted CollieSocket.*https:\/\/new\.example\.test/);
  await click('#pair-page a');
  await waitFor(() => evaluate("!document.querySelector('#account-home').hidden"), 'account list did not reopen');
  assert.ok(await evaluate(`[...document.querySelectorAll('main a[href^="#"], button')].every(el => {
    const css = getComputedStyle(el);
    return css.textDecorationLine === 'none' && parseFloat(css.borderTopWidth) > 0;
  })`), 'in-app navigation and actions use buttons, not underlined text');
  await screenshot('accounts');
  await click('#add-account');
  await waitFor(() => evaluate("!selectedAccount && location.hash === '#enroll/add'"), 'primary flow did not reopen');
  // "New QR" loses the same race: show the pairing and do not create a replacement QR.
  consumedSession = undefined;
  await evaluate(`pairingSession=${JSON.stringify({ ...offer, intent: 'pair_bridge' })}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M12 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  assert.equal(await evaluate("document.querySelector('#pair-new').textContent"), 'New account QR');
  const createsBeforeImportedNewQr = apiCalls.filter(route => route === 'pairing_create').length;
  const cancelsBeforeImportedNewQr = apiCalls.filter(route => route === 'pairing_cancel').length;
  cancelReportsImport = true;
  await click('#pair-new');
  await waitFor(() => apiCalls.filter(route => route === 'pairing_cancel').length > cancelsBeforeImportedNewQr
    && evaluate('!pairingBusy'), 'New QR did not finish after cancelling the current QR');
  assert.equal(apiCalls.filter(route => route === 'pairing_create').length, createsBeforeImportedNewQr, 'New QR must not replace a QR whose cancel found an imported device');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /Phone paired.*Encrypted CollieSocket/);
  assert.equal(await evaluate("pairingSession === null && document.querySelector('#pair-box').hidden"), true);
  await click('#pair-page a');
  extraDevices = [];
  await waitFor(() => evaluate("document.querySelectorAll('#devices-list li').length === 2"), 'linked device did not appear');
  assert.match(await evaluate("document.querySelector('#devices-list li:first-child').innerText"), /Primary phone\s+Encrypted CollieSocket\s+Active/);
  assert.match(await evaluate("document.querySelector('#devices-list article:last-child li:last-child').innerText"), /Linked tablet\s+Encrypted CollieSocket\s+Linked device · Active/);
  const relayMode = () => evaluate("document.querySelector('#relay-mode').textContent");
  assert.equal(await relayMode(), 'Encrypted CollieSocket', 'encrypted versions have the same protection summary');
  assert.equal(await evaluate("document.querySelectorAll('.device-revoke').length === 1 && !document.querySelector('.device-backup')"), true, 'the web page offered a backup, which only the desktop can do');
  const legacy = { label: 'Legacy phone', mode: 'legacy_unkeyed', active: true, endpoint_origin: 'https://legacy.example.test' };
  extraDevices = [legacy];
  await waitFor(async () => await relayMode() === 'Mixed encrypted and legacy push', 'active legacy and encrypted devices were not shown as mixed');
  assert.match(await evaluate("document.querySelector('#devices-list article:last-child li:last-child').innerText"), /Legacy phone\s+Legacy MollySocket/);
  assert.match(await evaluate("document.querySelector('#legacy-push-note').innerText"), /Collie encrypts notifications.*automatically.*Legacy MollySocket sends unencrypted alerts without message text.*manually/);
  extraDevices = [{ ...legacy, active: null }];
  await waitFor(async () => await relayMode() === 'Encrypted CollieSocket · Some devices unverified', 'uncertain activity was treated as confirmed legacy use');
  assert.equal(await evaluate("document.querySelector('#legacy-push-note').hidden"), true);
  extraDevices = [{ label: 'Unknown phone', mode: 'unknown', active: true }];
  await waitFor(() => evaluate("document.querySelector('#devices-list article:last-child li:last-child').innerText.includes('Protection unverified')"), 'unknown push type did not have a plain label');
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
  await waitFor(() => evaluate("document.querySelector('#devices-list article:last-child li:last-child').innerText.includes('Revoked')"), 'revoked state did not appear');
  assert.match(await evaluate("document.querySelector('#devices-list li:first-child').innerText"), /Primary phone\s+Encrypted CollieSocket\s+Active/);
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
  await evaluate("setupProviderChoice='managed'; location.hash='#setup/ntfy'");
  await waitFor(() => evaluate("!document.querySelector('#setup-panel-ntfy').hidden"), 'managed ntfy setup did not open');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-url').textContent"), 'https://push.example.test');
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-password').textContent"), '••••••');
  assert.match(await evaluate("$('setup-ntfy-managed').innerText"), /ntfy.*Manage users.*Collie Fetch.*Subscriber password.*as the token.*No username is needed/s);
  delayPhoneLogin = true;
  await click('#setup-password-show');
  await waitFor(() => apiCalls.includes('phone_login'), 'password reveal did not use the authenticated password command');
  await evaluate("location.hash='#setup/pair'");
  await waitFor(() => evaluate("document.querySelector('#setup-ntfy-password').textContent === '••••••'"), 'step change did not remask the subscriber password');
  await new Promise(resolve => setTimeout(resolve, 600));
  delayPhoneLogin = false;
  assert.equal(await evaluate("document.querySelector('#setup-ntfy-password').textContent"), '••••••', 'a late password response must not reveal after leaving its step');
  await evaluate("location.hash='#hosting'");
  await waitFor(() => evaluate("document.querySelector('#phone-whistle-status').textContent === 'Ready'"), 'phone server state was not shown on Overview');
  assert.equal(await evaluate("document.querySelector('#kde-whistle-status').closest('article').hidden"), true, 'headless web must hide desktop-only KDE jobs');
  assert.equal(apiCalls.includes('kup_status'), false, 'Overview must not perform KDE D-Bus status calls');
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M9 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  await evaluate("location.hash='#remote'");
  await waitFor(() => evaluate("!document.querySelector('#remote').hidden"), 'route workspace did not open before route-change pairing safety test');
  delayPairingCancel = true;
  const cancelsBeforeRouteChange = apiCalls.filter(route => route === 'pairing_cancel').length;
  const createsBeforeRouteChange = apiCalls.filter(route => route === 'pairing_create').length;
  const routesBeforeRouteChange = apiCalls.filter(route => route === 'set_route').length;
  await click('#remote-change');
  await evaluate("document.querySelector('#url-value').value='https://push.example.test'; document.querySelector('#remote-form').requestSubmit()");
  await waitFor(() => apiCalls.filter(route => route === 'pairing_cancel').length > cancelsBeforeRouteChange
    && evaluate("pairingRetirementBusy && document.querySelector('#pair-new').disabled && document.querySelector('#start-stop').disabled && document.querySelector('#relay-toggle').disabled && document.querySelector('#remote-save').disabled"), 'route mutation did not lock service, route, and pairing actions while QR cancellation was pending');
  await click('#pair-new');
  assert.equal(apiCalls.filter(route => route === 'pairing_create').length, createsBeforeRouteChange, 'a new pairing operation must not overlap route cancellation');
  assert.equal(apiCalls.filter(route => route === 'set_route').length, routesBeforeRouteChange, 'route mutation must wait for QR cancellation');
  delayPairingCancel = false;
  await waitFor(() => apiCalls.filter(route => route === 'set_route').length > routesBeforeRouteChange && evaluate("document.querySelector('#pair-box').hidden"), 'route mutation did not retire its active QR after cancellation');
  assert.ok(apiCalls.lastIndexOf('pairing_cancel') < apiCalls.lastIndexOf('set_route'), 'route update must wait for relay cancellation');
  assert.equal(await evaluate("document.querySelector('#allow-external').checked"), false, 'route edit must preserve self-hosted-only policy');
  // A Signal import that beats the route-change cancel keeps the route the phone just paired against.
  // The page ignores a new route submit until the previous write has finished.
  await waitFor(() => evaluate("pendingActions.size === 0 && !document.querySelector('#remote-change').disabled"), 'the previous route write did not finish');
  const routesBeforeImportedCancel = apiCalls.filter(route => route === 'set_route').length;
  const consumedBeforeImportedCancel = consumedSession;
  const linkedBeforeImportedCancel = linkedPaired;
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M11 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  cancelReportsImport = true;
  await click('#remote-change');
  await evaluate("document.querySelector('#url-value').value='https://push-imported.example.test'; document.querySelector('#remote-form').requestSubmit()");
  await waitFor(() => evaluate("!pairingRetirementBusy && document.querySelector('#remote-msg').textContent.includes('paired with the active QR')"), 'a route-change cancel that found an imported device did not report the pairing');
  assert.equal(apiCalls.filter(route => route === 'set_route').length, routesBeforeImportedCancel, 'Pack must not change the route a device just paired against');
  assert.match(await evaluate("document.querySelector('#pair-result').textContent"), /paired/);
  assert.doesNotMatch(await evaluate("document.querySelector('#remote-msg').textContent"), /cancelled/);
  assert.equal(await evaluate("pairingSession === null && document.querySelector('#pair-box').hidden"), true);
  consumedSession = consumedBeforeImportedCancel;
  linkedPaired = linkedBeforeImportedCancel;
  // Model a fresh active QR. A status poll must not see the previous QR's terminal state.
  offer = { ...offer, session_id: 'fresh-route-recovery', expires_at: Math.floor(Date.now() / 1000) + 300 };
  signalState = null;
  const routesBeforeFailedCancellation = apiCalls.filter(route => route === 'set_route').length;
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingBoundRouteFingerprint=routeFingerprint(hosting); drawPairingQr(21, 'M10 0h1v1z'); document.querySelector('#pair-box').hidden=false; updatePairingControls()`);
  nextPairingError = { route: 'pairing_cancel', error: 'synthetic cancellation failure' };
  await click('#remote-change');
  await evaluate("document.querySelector('#url-value').value='https://push-next.example.test'; document.querySelector('#remote-form').requestSubmit()");
  await waitFor(() => evaluate("!document.querySelector('#remote-msg').hidden && document.querySelector('#remote-msg').textContent.includes('route change was not sent') && !pairingRetirementBusy"), 'failed QR cancellation was not reported in the visible route workspace');
  assert.equal(apiCalls.filter(route => route === 'set_route').length, routesBeforeFailedCancellation, 'Pack must not change a route when QR cancellation is uncertain');
  assert.equal(await evaluate("pairingSession !== null && !document.querySelector('#pair-box').hidden"), true, 'a failed cancellation must keep the offer state visible for recovery');
  await click('nav a[href="#enroll"]');
  await waitFor(() => evaluate("!document.querySelector('#account-home').hidden"), 'account list did not open for recovery');
  await click('#add-account');
  await waitFor(() => evaluate("!document.querySelector('#pair-page').hidden && !document.querySelector('#pair-cancel').disabled"), 'pairing page did not open for recovery');
  await click('#pair-cancel');
  await waitFor(() => evaluate("document.querySelector('#pair-msg').textContent.includes('cancelled') && document.querySelector('#pair-box').hidden"), 'the active QR could not be explicitly cancelled after route-change failure');
  await evaluate("location.hash='#remote'");
  await waitFor(() => evaluate("!document.querySelector('#remote').hidden"), 'route workspace did not return after QR recovery');
  await click('#remote-cancel');
  await waitFor(() => evaluate("!document.querySelector('#remote-current').hidden"), 'route editor did not close after QR recovery');
  await evaluate("location.hash='#setup/pushes'");
  await waitFor(() => evaluate("!document.querySelector('#setup-policy-warning').hidden"), 'self-hosted-only policy did not explain the external branch restriction');
  assert.equal(await evaluate("document.querySelector('#setup-external-option').hidden"), true, 'setup navigation must not relax endpoint policy');
  await click('nav a[href="#hosting"]');
  await waitFor(() => evaluate("!document.querySelector('#hosting').hidden"), 'Overview did not open');
  await click('.socket-service details summary');
  assert.match(await evaluate("document.querySelector('#hosting').innerText"), /Legacy MollySocket sends unencrypted alerts without message text/);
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
  await waitFor(() => evaluate("document.querySelector('#start-stop').textContent === 'Start background services' && document.querySelector('#background-state').textContent.includes('stopped for this session')"), 'status polling did not confirm services stopped');
  assert.equal(apiCalls.filter(route => route === 'stop_hosting').length, stopCallsBefore + 1, 'confirm must send exactly one stop request');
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
  // Leaving the web page cancels its QR, which stops the Signal listener.
  const cancelsBeforeLeaving = apiCalls.filter(route => route === 'pairing_cancel').length;
  const creatingId = 'c0ffee00c0ffee00c0ffee00c0ffee00';
  await evaluate(`pairingSession=${JSON.stringify(offer)}; pairingCreating=${JSON.stringify(creatingId)}`);
  const desktopProofUrl = `http://127.0.0.1:${serverPort}/?desktop-proof=1#kup`;
  await cdp('Page.navigate', { url: desktopProofUrl });
  await waitFor(() => apiCalls.filter(route => route === 'pairing_cancel').length > cancelsBeforeLeaving, 'leaving the page did not cancel its QR');
  await waitFor(() => cancelledCreates.includes(creatingId), 'leaving the page did not cancel a QR that was still being created');
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#bg-text').textContent.includes('Last desktop response (this session): start at login allowed.')"),
    'synthetic portal answer was not shown as a current-session response');
  await waitFor(() => evaluate("document.querySelectorAll('#recovery-targets details').length === 2"), 'recovery phones did not load');
  assert.deepEqual(await evaluate(`[...document.querySelectorAll('#recovery-targets details')].map(d => [
    d.querySelector('.device-recovery-lock').hidden, d.querySelector('.device-recovery-erase').hidden,
    [...d.querySelector('select').options].map(o => o.value), d.querySelectorAll('input').length
  ])`), [[false, true, ['bounded_ttl'], 0], [true, false, ['until_reconnect'], 0]]);
  assert.deepEqual(await evaluate(`(() => {
    const d = recoveryTargetDetails({product:'collieim-android',installation_id:'11111111',unlinked:true,
      reachability:'unreachable',pending:['queued','accepted_by_provider'].map((state,i) => ({command_id:String(i),state,action:'erase'}))});
    return [d.querySelectorAll('.device-recovery-cancel').length,d.querySelector('.device-recovery-erase').parentElement.hidden];
  })()`), [2,true], 'offline listener must keep cancellation for every pending command');
  await waitFor(() => evaluate("document.querySelectorAll('.remote-phone').length === 3"), 'phones for remote lock and erase did not load');
  const phoneButtons = (index) => evaluate(`[...document.querySelectorAll('.remote-phone')[${index}].querySelectorAll('button')].map(b => b.textContent)`);
  assert.deepEqual(await phoneButtons(0), ['Approve…', 'Ignore'], 'a phone must be approved before anything can be sent');
  assert.deepEqual(await phoneButtons(1), ['Lock…', 'Cancel erase', 'Remove…'], 'a waiting erase must offer cancel, not a second erase');
  assert.deepEqual(await phoneButtons(2), ['Erase…', 'Remove…'], 'only what the phone allows may be offered');
  assert.match(await evaluate("document.querySelectorAll('.remote-phone')[1].innerText || document.querySelectorAll('.remote-phone')[1].textContent"), /Not linked to Signal here.*cannot confirm it.*until you cancel/s);
  assert.deepEqual(await evaluate(`(() => {
    const now = 1000000, c = { action: 'erase', until_cancelled: true, state: 'cancelled' };
    return [remoteCommandText({ ...c, last_sent_at: now - 60 }, now).includes('can still run until'),
      remoteCommandText({ ...c, last_sent_at: now - 7 * 3600 }, now), remoteCommandText({ ...c, state: 'queued' }, now)];
  })()`), [true, null, 'Erase waiting to be sent.'], 'cancelling must say how long a sent erase can still run');
  // Approving sends exactly the code that was shown for comparison.
  await evaluate("location.hash = 'enroll'; $('recovery-key-panel').open = true; document.querySelector('.remote-phone button').click()");
  await waitFor(() => evaluate("$('confirm-dialog').open && $('confirm-body').textContent.includes('89AB-CDEF-0123-4567-89AB-CDEF')"), 'approval did not show the phone code');
  await evaluate("$('confirm-ok').click()");
  await waitFor(() => evaluate("window.remoteCalls.some(([c]) => c === 'remote_approve')"), 'approval was not sent');
  assert.deepEqual(await evaluate("window.remoteCalls.find(([c]) => c === 'remote_approve')[1]"),
    { installationId: ids[0], fingerprint: '89AB-CDEF-0123-4567-89AB-CDEF' });
  // An erase needs both the phone's name and the passphrase.
  await waitFor(() => evaluate("!recoveryBusy"), 'approval did not finish');
  await evaluate("document.querySelectorAll('.remote-phone')[2].querySelector('button').click()");
  await waitFor(() => evaluate("$('recovery-erase-dialog').open"), 'erase did not ask for confirmation');
  const typeInto = (id, value) => evaluate(`$('${id}').value = ${JSON.stringify(value)}; $('${id}').dispatchEvent(new Event('input'))`);
  await typeInto('recovery-erase-passphrase-input', 'synthetic');
  assert.equal(await evaluate("$('recovery-erase-ok').disabled"), true);
  await typeInto('recovery-erase-confirm-input', ids[2].slice(-8));
  await evaluate("$('recovery-erase-ok').click()");
  await waitFor(() => evaluate("window.remoteCalls.some(([c]) => c === 'remote_send')"), 'erase was not sent');
  assert.deepEqual(await evaluate("window.remoteCalls.find(([c]) => c === 'remote_send')[1]"),
    { installationId: ids[2], action: 'erase', confirmation: ids[2].slice(-8), passphrase: 'synthetic' });
  await waitFor(() => evaluate("!recoveryBusy"), 'erase did not finish');
  // Every QR can fill the window, follows its source and closes with it.
  assert.equal(await evaluate("document.querySelectorAll('.phone-link svg').length === document.querySelectorAll('.qr-enlarge').length"), true);
  await evaluate("$('remote-add').click()");
  await waitFor(() => evaluate("!$('remote-add-box').hidden"), 'the code for a new phone was not shown');
  const smallQr = await evaluate("$('remote-qr').getBoundingClientRect().width");
  await evaluate("$('remote-qr').nextElementSibling.click()");
  const [large, windowWidth, windowHeight] = await evaluate("(() => { const r = $('qr-large').getBoundingClientRect(); return [Math.min(r.width, r.height), innerWidth, innerHeight]; })()");
  assert.ok(large > smallQr && large >= Math.min(windowWidth, windowHeight - 80), 'the enlarged QR does not fill the window');
  if (process.env.PACK_RECOVERY_SCREENSHOTS) {
    const { data } = await cdp('Page.captureScreenshot', {});
    await writeFile(path.join(process.env.PACK_RECOVERY_SCREENSHOTS, 'qr-large.png'), Buffer.from(data, 'base64'));
  }
  await evaluate("drawPairingQr(40, 'M2 2h1v1h-1z', $('remote-qr'))");
  await waitFor(() => evaluate("$('qr-large').innerHTML.includes('M2 2h1v1h-1z')"), 'the enlarged QR did not follow a new code');
  await evaluate("$('remote-add-box').hidden = true");
  await waitFor(() => evaluate("!$('qr-dialog').open"), 'the enlarged QR outlived its code');
  await evaluate("location.hash = 'kup'");
  await waitFor(() => evaluate("!$('kup').hidden"), 'could not return to background settings');
  assert.equal(await evaluate("recoveryDeliveryText('acked','rejected')"), 'The phone rejected the request.');
  assert.equal(await evaluate("document.querySelector('#kde-whistle-status').closest('article').hidden"), false, 'desktop transport must show the KDE job');
  assert.equal(await evaluate("document.querySelector('#phone-whistle-status').textContent"), 'Off (optional)', 'phone server state must be independent from KDE');
  assert.equal(await evaluate("document.querySelector('#kde-whistle-status').textContent"), 'Ready on this computer', 'KDE server state must be independent from the phone server');
  assert.equal(await evaluate("!document.querySelector('a[href=\"#kup\"][data-capability=desktop]').hidden"), true, 'desktop Overview must link to login settings');
  if (process.env.PACK_RECOVERY_SCREENSHOTS) {
    await evaluate("location.hash = 'enroll'");
    await waitFor(() => evaluate("!$('enroll').hidden && !$('account-home').hidden"), 'could not show recovery setup');
    await evaluate("$('recovery-key-panel').open = true; if ($('remote-add-box').hidden) $('remote-add').click()");
    await waitFor(() => evaluate("!$('remote-add-box').hidden"), 'the code for a new phone was not shown');
    for (const width of [560, 360]) {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height: 800, deviceScaleFactor: 1, mobile: false });
      await evaluate('document.fonts.ready.then(() => window.scrollTo(0, 0))');
      const clip = await evaluate("(() => {const {x,y,width,height} = $('recovery-key-panel').getBoundingClientRect(); return {x,y,width,height,scale:1};})()");
      const { data } = await cdp('Page.captureScreenshot', { captureBeyondViewport: true, clip });
      await writeFile(path.join(process.env.PACK_RECOVERY_SCREENSHOTS, 'recovery-' + width + '.png'), Buffer.from(data, 'base64'));
    }
    await cdp('Emulation.clearDeviceMetricsOverride');
    await evaluate("location.hash = 'kup'");
    await waitFor(() => evaluate("!$('kup').hidden"), 'could not return to background settings');
  }
  backgroundStatus = { ...backgroundStatus, outcome: null, error: 'synthetic portal transport failure' };
  await evaluate(`window.__proofBackgroundStatus=${JSON.stringify(backgroundStatus)}; refreshBackground()`);
  await waitFor(() => evaluate("document.querySelector('#bg-text').textContent.includes('earlier in this session')"),
    'a portal error after an answer was incorrectly treated as a previous-session answer');
  assert.doesNotMatch(await evaluate("document.querySelector('#bg-text').textContent"), /from an earlier session/);
  // The desktop supervisor disappears after accepting Stop. Its next status rejects instead of returning null.
  await evaluate(`{
    const originalInvoke = window.__TAURI__.core.invoke;
    window.lifecycleCalls = [];
    window.__TAURI__.core.invoke = async (command, args) => {
      if (command === 'stop_hosting' || command === 'start_hosting') {
        lifecycleCalls.push(command);
        return null;
      }
      if (command === 'supervisor_status' && lifecycleCalls.at(-1) === 'stop_hosting') {
        throw window.socketError || 'the supervisor is not running (No such file or directory (os error 2))';
      }
      return originalInvoke(command, args);
    };
    location.hash = 'hosting';
  }`);
  await waitFor(() => evaluate("view === 'hosting' && !$('start-stop').disabled"), 'desktop services were not ready');
  await evaluate("$('start-stop').click(); $('confirm-ok').click()");
  await waitFor(() => evaluate("$('start-stop').textContent === 'Start background services' && !$('start-stop').disabled"),
    'desktop Stop left a disabled Stop button after the supervisor exited');
  await evaluate("window.socketError = 'the supervisor is not running (Permission denied (os error 13))'; refreshHosting({ force: true })");
  const socketMessage = await evaluate("$('background-state').textContent");
  assert.match(socketMessage, /unknown.*Permission denied/);
  assert.doesNotMatch(socketMessage, /supervisor is not running/);
  assert.equal(await evaluate("$('barkup-phone').disabled && $('remote-save').disabled && $('relay-toggle').disabled"), true);
  await evaluate("$('start-stop').click(); $('confirm-cancel').click()");
  assert.deepEqual(await evaluate('lifecycleCalls'), ['stop_hosting']);
  await evaluate("$('start-stop').click()");
  assert.match(await evaluate("$('confirm-dialog').innerText"), /public access/);
  await evaluate("$('confirm-ok').click()");
  await waitFor(() => evaluate("hostingState === 'running' && !$('barkup-phone').disabled"), 'desktop restart did not restore backup controls');
  assert.deepEqual(await evaluate('lifecycleCalls'), ['stop_hosting', 'start_hosting']);
  await evaluate("location.hash = 'kup'");

  backgroundStatus = { ...backgroundStatus, outcome: null, error: null, last_answered_this_session: false };
  await cdp('Page.reload', { ignoreCache: true });
  await waitFor(() => evaluate("document.readyState === 'complete' && document.querySelector('#bg-text').textContent.includes('Last desktop response from an earlier session')"),
    'a reopened window did not identify the persisted portal response as prior-session history');
  assert.match(await evaluate("document.querySelector('#bg-text').textContent"), /Current permission is unknown/);
  assert.equal(await evaluate("document.querySelector('#barkup-tunnel').disabled"), true);
  servicesRunning = true;
  phoneProvider = 'this_computer';
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  remote = { public_url: 'https://push.example.test', endpoint_policy: 'allow_external', active: true,
    route: { kind: 'url', url: 'https://push.example.test' }, tls_ends: 'Your HTTPS proxy', provider: { state: 'running', responding: true } };
  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/?desktop-proof=1&viewport-proof=1#kup` });
  await waitFor(() => evaluate("document.readyState === 'complete' && hostingState === 'running' && hosting?.remote?.provider?.responding === true && hosting?.devices_verified === true"),
    'viewport proof did not establish a ready, verified phone setup state');
  await evaluate("location.hash='#hosting'");
  await waitFor(() => evaluate("view === 'hosting' && !document.querySelector('#barkup-pair').disabled"), 'local backup server was not ready');
  assert.equal(await evaluate("document.querySelector('#barkup-details').open"), false);
  await evaluate("document.querySelector('#barkup-details summary').click(); document.querySelector('#barkup-pair').click()");
  await waitFor(() => evaluate("document.querySelector('#barkup-payload').value.includes('fixture-only')"), 'local code did not appear');
  await evaluate("document.querySelector('#barkup-details summary').click()");
  await waitFor(() => evaluate("document.querySelector('#barkup-payload').value === '' && document.querySelector('#barkup-offer').hidden"), 'closing setup retained the pairing code');
  await evaluate("document.querySelector('#barkup-details').open=true; document.querySelector('#barkup-phone').click(); document.querySelector('#barkup-details').open=false");
  await waitFor(() => evaluate("typeof window.finishPhoneQr === 'function'"), 'phone pairing was not requested');
  await evaluate("window.finishPhoneQr()");
  await waitFor(() => evaluate("!document.querySelector('#barkup-phone-box').hidden && !!document.querySelector('#barkup-qr path')"), 'phone backup QR did not appear');
  await evaluate("document.querySelector('#barkup-phone').click()");
  assert.equal(await evaluate("document.querySelector('#barkup-qr').childElementCount"), 0);
  await evaluate("setupPairingAccepted=true");
  assert.equal(await evaluate("document.querySelector('#barkup-tunnel').checked"), false);
  await screenshot('overview');
  await evaluate("window.finishPhoneQr = null; document.querySelector('#barkup-phone').click()");
  await waitFor(() => evaluate("!!window.finishPhoneQr"), 'second phone QR was not requested');
  await evaluate('window.finishPhoneQr()');
  await waitFor(() => evaluate("!document.querySelector('#barkup-phone-box').hidden"), 'second phone QR did not appear');
  await click('#barkup-access summary');
  for (const tunnel of [true, false]) {
    await click('#barkup-tunnel');
    await waitFor(() => evaluate(`window.lastBackup?.tunnel === ${tunnel} && !document.querySelector('#barkup-tunnel').disabled`), 'backup access did not settle');
    assert.deepEqual(await evaluate('window.lastBackup'), {enabled:true, phone:true, tunnel});
    assert.equal(await evaluate("document.querySelector('#barkup-tunnel').checked"), tunnel);
    assert.equal(await evaluate("document.querySelector('#barkup-qr').childElementCount"), 0, 'old backup QR survived a tunnel change');
  }
  const renderedHashes = ['#hosting', '#remote', '#enroll', '#kup', '#setup/pushes', '#setup/ntfy', '#setup/pair', '#setup/test'];
  await evaluate("setupProviderChoice='managed'");
  for (const colorScheme of ['light', 'dark']) {
    await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: colorScheme }] });
    for (const width of [420, 560, 1280]) {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height: 900, deviceScaleFactor: 1, mobile: false });
      for (const hash of renderedHashes) {
        await evaluate(`location.hash=${JSON.stringify(hash)}`);
        const visibleStep = hash.startsWith('#setup/')
          ? `!document.querySelector('#setup').hidden && document.querySelector('#setup-recovery').hidden && !document.querySelector('#setup-panel-${hash.slice('#setup/'.length)}').hidden`
          : `!document.querySelector('${hash}').hidden`;
        await waitFor(() => evaluate(`location.hash === ${JSON.stringify(hash)} && (${visibleStep})`), `the intended view did not render for ${hash} at ${width}px`);
        if (hash.startsWith('#setup/')) {
          const step = hash.slice('#setup/'.length);
          assert.equal(await evaluate(`document.activeElement.id === 'setup-${step}-title'`), true,
            `keyboard focus must land on the ${step} panel heading at ${width}px in ${colorScheme} theme`);
          for (const type of ['keyDown', 'keyUp']) {
            await cdp('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
          }
          assert.equal(await evaluate(`document.activeElement.closest('#setup-panel-${step}') !== null && document.activeElement.getClientRects().length > 0`), true,
            `Tab must reach a visible control in the ${step} panel at ${width}px in ${colorScheme} theme`);
          await evaluate(`document.querySelector('#setup-panel-${step} [tabindex="-1"]').focus()`);
        }
        assert.equal(await evaluate('document.documentElement.scrollWidth <= window.innerWidth'), true, `horizontal overflow at ${width}px in ${colorScheme} theme on ${hash}`);
      }
      assert.equal(await evaluate("getComputedStyle(document.querySelector('#pair-qr')).backgroundColor"), 'rgb(255, 255, 255)', `QR contrast changed in ${colorScheme} theme`);
    }
  }
  assert.equal(await evaluate("new Set([...document.querySelectorAll('[id]')].map(node => node.id)).size === document.querySelectorAll('[id]').length"), true, 'canonical setup workspaces must keep DOM IDs unique');
  await evaluate("location.hash='#enroll'");
  await waitFor(() => evaluate("view === 'enroll'"), 'Devices not shown');
  await evaluate(`
    window.mollyStatus = {...hosting, devices_verified:true, devices: [], molly_origin: null};
    const originalInvoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (command, args) => {
      if (command === 'supervisor_status') return window.mollyStatus;
      if (command === 'open_collie_download') {
        (window.downloads ||= []).push(args.url);
        if (window.failDownload) throw new Error('test browser unavailable');
        return;
      }
      if (command === 'mirror_hosts') return [['192.168.1.25', 'Wi-Fi']];
      if (command === 'mirror_start') return {id:'fixture',seconds:120,qr:{size:21,path:'M1 0h1v1z'}};
      if (command === 'mirror_poll') return window.mirrorResult || null;
      if (command === 'mirror_stop') {window.mirrorStopped=args.id; return;}
      if (command === 'molly_link') {
        if (window.delayMolly) await new Promise(resolve => { window.completeMolly = resolve; });
        return {size: 21, path: 'M1 0h1v1z'};
      }
      if (command === 'set_molly') {
        if (args.parameters) window.mollyStatus.devices = [
          {account_id:'${accountId}',device_id:2,active:true,mode:'molly_primary',endpoint_origin:args.origin},
        ];
        window.mollyStatus.molly_origin = args.origin;
        return {status:window.mollyStatus, provider_accepted:true};
      }
      return originalInvoke(command,args);
    };
    showHosting(window.mollyStatus);
    $('molly-panel').open = true;
  `);
  await cdp('Emulation.setDeviceMetricsOverride', {width:1120,height:900,deviceScaleFactor:1,mobile:false});
  await screenshot('molly-setup');
  await cdp('Emulation.setDeviceMetricsOverride', {width:420,height:900,deviceScaleFactor:1,mobile:false});
  assert.equal(await evaluate(`$('molly-box').hidden && $('molly-panel').innerText.includes('connection add') &&
    $('molly-input').type === 'password' && document.documentElement.scrollWidth <= innerWidth`), true,
    'Molly setup must explain the private line before scanning and fit a narrow window');
  await screenshot('molly-setup-narrow');
  await cdp('Emulation.setDeviceMetricsOverride', {width:1120,height:900,deviceScaleFactor:1,mobile:false});
  await evaluate('window.delayMolly = true');
  await click('#molly-qr-show');
  await evaluate(`new Promise(resolve => {
    $('molly-panel').addEventListener('toggle', resolve, {once:true});
    $('molly-panel').open = false;
  }).then(() => { $('molly-panel').open = true; window.delayMolly = false; window.completeMolly(); })`);
  assert.equal(await evaluate("$('molly-box').hidden && !$('molly-qr').childElementCount"), true, 'stale Molly QR displayed after reopening');
  await click('#molly-qr-show');
  await waitFor(() => evaluate("!!$('molly-qr').querySelector('path')"), 'missing Molly QR');
  await evaluate(`$('molly-input').value='connection add ${accountId} 2 synthetic-private https://push.example.test/topic'; $('molly-input').dispatchEvent(new Event('input'))`);
  await click('#molly-import');
  assert.equal(await evaluate("$('molly-input').value === '' && $('confirm-dialog').open && !$('confirm-body').textContent.includes('synthetic-private')"),true);
  await click('#confirm-ok');
  await waitFor(() => evaluate("!!document.querySelector('#devices-list .add-linked') && $('devices-list').textContent.includes('Molly primary')"), 'Molly account unavailable for linked pairing');
  await evaluate('window.savedRelay = window.mollyStatus.relay_enabled; window.mollyStatus.relay_enabled = false; showHosting(window.mollyStatus)');
  assert.match(await evaluate("$('molly-state').textContent"), /Resume CollieSocket/);
  await screenshot('molly-paused');
  await evaluate('window.mollyStatus.relay_enabled = window.savedRelay; window.mollyStatus.molly_incomplete = true; showHosting(window.mollyStatus)');
  assert.match(await evaluate("$('molly-state').textContent"), /without importing again/);
  await screenshot('molly-recovery');
  await evaluate('window.mollyStatus.molly_incomplete = false; showHosting(window.mollyStatus)');
  await evaluate("$('molly-panel').open = false");
  await waitFor(() => evaluate("!$('molly-panel').open"), 'Molly settings did not collapse');
  assert.match(await evaluate("$('devices-list').innerText"), /Try Collie without switching/);
  assert.match(await evaluate("$('devices-list').innerText"), /Paired with CollieSocket on this computer/);
  assert.match(await evaluate("$('relay-toggle').textContent"), /^(Pause|Resume) CollieSocket$/);
  await screenshot('molly-invite');
  await click('.collie-invite .mirror-open');
  await waitFor(() => evaluate("!$('mirror-start').disabled"), 'missing private network');
  await screenshot('mirror-setup');
  await click('#mirror-start');
  await waitFor(() => evaluate("!!$('mirror-qr').querySelector('path')"), 'missing transfer QR');
  await click('#mirror-close');
  assert.equal(await evaluate("window.mirrorStopped === 'fixture' && !$('mirror-qr').childElementCount"), true);
  await click('.collie-invite .mirror-open');
  await evaluate("window.mirrorResult = {size:21,path:'M2 0h1v1z',check:'abc123ef',remaining_ms:32000}");
  await click('#mirror-start');
  await waitFor(() => evaluate("$('mirror-status').innerText.includes('abc123ef')"), 'no match code');
  assert.ok(await evaluate("parseInt($('mirror-time').textContent) <= 32"), 'a delayed poll reset the display lifetime');
  await screenshot('mirror-link');
  await evaluate("window.originalNow = Date.now; Date.now = () => window.originalNow() - 3600000; mirrorSession.until = performance.now() - 1");
  await waitFor(() => evaluate("!$('mirror-qr').childElementCount && $('mirror-status').innerText.includes('expired')"), 'expired QR left on screen');
  await evaluate('Date.now = window.originalNow');
  await click('#mirror-close');
  await click('.download:not(.secondary)');
  await evaluate('window.failDownload = true');
  await click('.download.secondary');
  await waitFor(() => evaluate("document.querySelector('.collie-invite [role=status]').innerText.includes('https://collie.im/#get')"), 'missing browser fallback');
  assert.deepEqual(await evaluate('window.downloads'), ['https://repo.collie.im/', 'https://collie.im/#get']);
  await evaluate('window.failDownload = false');
  await click('.download.secondary');
  await cdp('Emulation.setDeviceMetricsOverride', {width:420,height:800,deviceScaleFactor:1,mobile:false});
  assert.equal(await evaluate('document.documentElement.scrollWidth <= window.innerWidth'), true);
  await screenshot('molly-narrow');
  await cdp('Emulation.setDeviceMetricsOverride', {width:1120,height:900,deviceScaleFactor:1,mobile:false});
  await click('#devices-list .add-linked');
  await waitFor(() => evaluate("!$('pair-page').hidden && !$('collie-link-help').hidden"), 'linked-device instructions missing');
  await click('#collie-link-help summary');
  assert.match(await evaluate("$('collie-link-help').innerText"), /Copy linking code.*Link without scanning/);
  await screenshot('molly-link');
  await click('#pair-page a');
  await waitFor(() => evaluate("!$('account-home').hidden"), 'account list did not return');
  await evaluate(`window.mollyStatus.devices.push({account_id:'${accountId}',device_id:2,active:true,mode:'encrypted_v4',is_primary:false,label:'Collie tablet',endpoint_origin:window.mollyStatus.molly_origin}); showHosting(window.mollyStatus)`);
  assert.equal(await evaluate("document.querySelector('.collie-invite') === null"), true);
  await screenshot('molly-connected');
  await evaluate("$('molly-panel').open = true");
  await click('#molly-toggle');
  await click('#confirm-ok');
  await waitFor(() => evaluate("$('molly-toggle').textContent === 'Resume Molly notifications'"), 'Molly pause not reflected');
  await click('#molly-toggle');
  await click('#confirm-ok');
  await waitFor(() => evaluate("$('molly-toggle').textContent === 'Turn off Molly notifications'"), 'Molly resume not reflected');
  await evaluate(`$('molly-input').value='connection add ${accountId} 3 synthetic-replacement https://push.example.test/new'; $('molly-input').dispatchEvent(new Event('input'))`);
  await click('#molly-import');
  assert.equal(await evaluate("$('confirm-body').textContent.includes('Pair them again') && $('confirm-ok').textContent === 'Replace registration'"), true);
  await click('#confirm-cancel');
  assert.equal(await evaluate("$('molly-input').value"), '');
  assert.equal(await evaluate('document.documentElement.scrollWidth <= window.innerWidth'),true);
  // "Also back up this phone": a question before network access, then only a number that disappears again.
  const backupShot = async name => {
    if (!process.env.PACK_UI_SCREENSHOTS) return;
    await evaluate('document.fonts.ready');
    const { data } = await cdp('Page.captureScreenshot', {});
    await writeFile(path.join(scratch, name + '.png'), Buffer.from(data, 'base64'));
  };
  const backupText = () => evaluate("$('backup-dialog').open ? $('backup-dialog').innerText : ''");
  await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }] });
  await cdp('Page.navigate', { url: `http://127.0.0.1:${serverPort}/?desktop-proof=1&backup-proof=1#enroll` });
  await waitFor(() => evaluate("document.readyState === 'complete' && view === 'enroll' && hosting?.devices_verified === true"), 'devices did not load for the backup proof');
  await evaluate(`(() => {
    const phone = (number, more) => ({ account_id: '${accountId}', device_id: 2, receiver_id: 'dddddddd-dddd-4ddd-8ddd-dddddddddd0' + number,
      label: 'Phone ' + number, is_primary: number === 1, mode: 'encrypted_v4', active: true, state: 'active', endpoint_origin: 'https://push.example.test', ...more });
    const fixture = window.backup = { calls: [], error: null, late: null };
    const current = window.__proofStatus;
    current.barkup = { ...current.barkup, enabled: false, phone: false, tunnel: false, service: null };
    current.devices = [phone(1, { label: 'Pixel' }), phone(2, { mode: 'encrypted_v3' }), phone(3, { active: false, state: 'revoked' })];
    const original = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (command, args) => {
      if (command === 'set_barkup') {
        fixture.calls.push([command, { ...args }]);
        Object.assign(current.barkup, args, { service: { responding: true, pid: 500 } });
        return current;
      }
      if (command !== 'barkup_offer_phone') return original(command, args);
      fixture.calls.push([command, { ...args }]);
      if (fixture.wait) await new Promise(resolve => { fixture.late = resolve; });
      if (fixture.error) throw fixture.error;
      return { confirmation_code: '048213', expires_at: new Date(Date.now() + 600000).toISOString() };
    };
    return refreshHosting({ force: true });
  })()`);
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1120, height: 900, deviceScaleFactor: 1, mobile: false });
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.device-backup')].map(button => [button.textContent, button.getAttribute('aria-label')])"),
    [['Also back up this phone', 'Also back up this phone: Pixel']], 'only an active encrypted v4 phone can get a backup offer');
  assert.equal(await evaluate("$('backup-accounts').hidden"), true);
  await backupShot('backup-button');
  const pausedState = "(() => { const button = document.querySelector('.device-backup'); return [button.disabled, button.getAttribute('aria-describedby'), $('backup-paused').hidden]; })()";
  assert.deepEqual(await evaluate(pausedState), [false, null, true]);
  await evaluate('window.__proofStatus.relay_enabled = false; refreshHosting({ force: true })');
  assert.deepEqual(await evaluate(pausedState), [true, 'backup-paused', false], 'a paused CollieSocket did not disable the button and say why');
  assert.match(await evaluate("$('backup-paused').innerText"), /paused. Resume it in Overview/);
  await backupShot('backup-paused');
  await evaluate('window.__proofStatus.relay_enabled = true; refreshHosting({ force: true })');
  assert.deepEqual(await evaluate(pausedState), [false, null, true], 'the button stayed disabled after resuming');

  // Network access needs an answer. Cancel changes nothing.
  await click('.device-backup');
  await waitFor(() => evaluate("$('confirm-dialog').open"), 'turning on network access was not asked');
  assert.match(await evaluate("$('confirm-body').innerText"), /port 18083 on this computer’s private network/);
  await backupShot('backup-question');
  await click('#confirm-cancel');
  await evaluate('new Promise(resolve => setTimeout(resolve, 50))');
  assert.deepEqual(await evaluate('[window.backup.calls, $("backup-dialog").open, hosting.barkup.phone]'), [[], false, false], 'a refusal turned on access or sent a request');
  await click('.device-backup');
  await click('#confirm-ok');
  await waitFor(() => evaluate("$('backup-code').textContent === '048213'"), 'the number did not appear');
  const phoneRequest = ['barkup_offer_phone', { accountId, receiverId: 'dddddddd-dddd-4ddd-8ddd-dddddddddd01' }];
  assert.deepEqual(await evaluate('window.backup.calls'),
    [['set_barkup', { enabled: true, phone: true, keepTunnel: true }], phoneRequest], 'access from away was not left as it is');
  const shown = await backupText();
  for (const text of ['Open the notification on your phone and enter this number.', 'Unlock Collie first', 'Pack can’t see whether the request arrived',
    'Older versions of Collie do not support this', 'check that Collie on this phone says that it is connected', 'one account per backup folder', 'Close']) assert.ok(shown.includes(text), `missing: ${text}`);
  assert.match(await evaluate("$('backup-expiry').textContent"), /^(10:00|9:5\d)$/);
  await backupShot('backup-number');
  await cdp('Emulation.setDeviceMetricsOverride', { width: 360, height: 800, deviceScaleFactor: 1, mobile: false });
  assert.equal(await evaluate(`document.documentElement.scrollWidth <= innerWidth && $('backup-dialog').scrollWidth <= $('backup-dialog').clientWidth
    && $('backup-code').scrollWidth <= $('backup-code').clientWidth`), true, 'the number does not fit in a narrow window');
  await backupShot('backup-number-360');
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1120, height: 900, deviceScaleFactor: 1, mobile: false });

  // Every way out clears the number.
  const cleared = async why => assert.equal(await evaluate("$('backup-code').textContent === '' && !$('backup-code').hasAttribute('aria-label') && $('backup-number').hidden && !document.documentElement.innerHTML.includes('048213')"), true, `the number stayed after ${why}`);
  const showNumber = async () => {
    if (await evaluate("$('backup-dialog').open")) await click('#backup-retry'); else await click('.device-backup');
    await waitFor(() => evaluate("$('backup-code').textContent === '048213'"), 'the number did not come back');
  };
  await click('#backup-close');
  await cleared('closing');
  assert.equal(await evaluate("$('devices-result').textContent"), 'If your phone still shows a backup request that you did not finish, decline it.');
  await evaluate('window.backup.calls = []; window.__proofStatus.barkup.tunnel = true; refreshHosting({ force: true })');
  await showNumber();
  assert.deepEqual(await evaluate('window.backup.calls'), [phoneRequest], 'existing network access was changed or asked again');
  await evaluate("window.originalNow = Date.now; Date.now = () => window.originalNow() + 601000; tick(); Date.now = window.originalNow");
  await cleared('expiry');
  assert.match(await backupText(), /The number expired/);
  await showNumber();
  await evaluate("window.__proofStatus.barkup.service = { responding: true, pid: 501 }; refreshHosting({ force: true })");
  await cleared('a restart');
  assert.match(await backupText(), /restarted or stopped/);
  await showNumber();
  await evaluate("location.hash = 'remote'");
  await waitFor(() => evaluate("view === 'remote' && !$('backup-dialog').open"), 'the dialog survived leaving the page');
  await cleared('leaving the page');
  await evaluate("location.hash = 'enroll'");
  await waitFor(() => evaluate("view === 'enroll'"), 'devices did not come back');
  await evaluate('window.backup.wait = true');
  await click('.device-backup');
  await waitFor(() => evaluate('!!window.backup.late'), 'no request was sent');
  // The folder may already hold backups of an account that has no phone in the list.
  assert.match(await backupText(), /one account per backup folder/, 'the dialog did not name the limit before the number');
  await click('#backup-close');
  await evaluate('window.backup.wait = false; window.backup.late(); new Promise(resolve => setTimeout(resolve, 50))');
  await cleared('a late answer');

  // Every error of the command has its own words, and none leaves a number.
  const source = await readFile(path.join(root, 'desktop/core/src/backup_offer.rs'), 'utf8');
  const codes = [...source.match(/const CODES[^;]*; \d+\] = \[([^\]]*)\]/)[1].matchAll(/"(\w+)"/g)].map(match => match[1]);
  assert.equal(codes.length, 14);
  for (const code of [...codes, 'no_answer', 'number_mismatch']) {
    await evaluate(`window.backup.error = '${code}'`);
    // Clicks here do not move focus, so put it where a keyboard user's would be.
    if (await evaluate("$('backup-dialog').open")) { await evaluate("$('backup-retry').focus()"); await click('#backup-retry'); } else await click('.device-backup');
    await waitFor(() => evaluate("$('backup-status').className.includes('bad')"), `no error for ${code}`);
    const text = await evaluate("$('backup-status').textContent");
    assert.ok(text.length > 30 && !text.includes('_'), `no words for ${code}: ${text}`);
    assert.equal(await evaluate("$('backup-number').hidden && !$('backup-qr').hidden"), true);
    assert.equal(await evaluate("$('backup-retry').classList.contains('secondary')"), code === 'number_mismatch', `wrong emphasis on Try again for ${code}`);
    if (code === 'number_mismatch') {
      assert.equal(await evaluate('document.activeElement.id'), 'backup-close', 'a mismatch left focus off the safe action');
      // Narrow windows stack the actions at one width, in the order Tab reaches them.
      for (const width of [320, 1120]) {
        await cdp('Emulation.setDeviceMetricsOverride', { width, height: 800, deviceScaleFactor: 1, mobile: false });
        const boxes = await evaluate("[...document.querySelectorAll('#backup-dialog .confirm-actions button')].map(button => { const box = button.getBoundingClientRect(); return [Math.round(box.width), Math.round(box.top), Math.round(box.left)]; })");
        if (width === 320) assert.ok(boxes.every((box, i) => box[0] === boxes[0][0] && box[2] === boxes[0][2] && (!i || box[1] > boxes[i - 1][1])), `uneven stacked actions: ${boxes}`);
        else assert.ok(boxes.every((box, i) => box[1] === boxes[0][1] && (!i || box[2] > boxes[i - 1][2])), `actions left their row: ${boxes}`);
        await backupShot(`backup-mismatch-${width}`);
        await evaluate("$('backup-close').focus()");
        for (const id of ['backup-qr', 'backup-retry']) {
          for (const type of ['rawKeyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
          assert.equal(await evaluate('document.activeElement.id'), id, 'Tab left the order of the actions');
        }
      }
    }
    if (code === 'provider_unreachable') await backupShot('backup-error');
  }
  await click('#backup-qr');
  await waitFor(() => evaluate("view === 'hosting' && document.activeElement.id === 'barkup-phone' && !$('backup-dialog').open"), 'the way to the QR code is missing');

  // With several accounts, the device list says so too.
  await evaluate("location.hash = 'enroll'; window.backup.error = null; window.__proofStatus.devices[1] = { ...window.__proofStatus.devices[0], account_id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc', receiver_id: 'dddddddd-dddd-4ddd-8ddd-dddddddddd09', label: 'Work phone' }; refreshHosting({ force: true })");
  await waitFor(() => evaluate("view === 'enroll' && document.querySelectorAll('.device-backup').length === 2"), 'the second account is missing');
  assert.match(await evaluate("$('backup-accounts').hidden ? '' : $('backup-accounts').innerText"), /one account per backup folder/);
  assert.deepEqual(runtimeExceptions, [], `browser JavaScript exceptions: ${runtimeExceptions.join('; ')}`);
  await Promise.race([cdp('Browser.close'), browserExited]);
  console.log('Headless browser proof passed: token recovery race, uncertain service status, Signal QR pairing (rotation, rejection, Signal loss with Paste, page-close cancel), Molly setup, pause, resume and replacement warning, revocation, stop/route confirmation, and synthetic portal answer/error/reopen states, and backup offers to a connected phone.');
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
