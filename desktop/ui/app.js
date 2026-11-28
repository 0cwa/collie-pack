'use strict';

const desktopTransport = !!window.__TAURI__;
let webToken = null;
const webSignIn = document.getElementById('web-sign-in');
if (!desktopTransport) {
  document.body.classList.add('headless');
  for (const node of document.querySelectorAll('[data-capability="desktop"]')) node.hidden = true;
  setWebToken(sessionStorage.getItem('collie-pack-token'));
}
function setWebToken(token) {
  webToken = token;
  webSignIn.hidden = !!token;
  if (token) sessionStorage.setItem('collie-pack-token', token);
  else sessionStorage.removeItem('collie-pack-token');
}
webSignIn.addEventListener('click', () => {
  const token = window.prompt('Enter the Collie Pack web session token')?.trim();
  if (token) {
    setWebToken(token);
    refreshHosting();
  }
});
async function invoke(command, args) {
  if (desktopTransport) return window.__TAURI__.core.invoke(command, args);
  if (!webToken) throw new Error('A web session token is required.');
  const token = webToken;
  const response = await fetch(`/api/${encodeURIComponent(command)}`, {
    method: 'POST',
    headers: { 'Authorization': `Bearer ${token}`, 'Content-Type': 'application/json' },
    body: JSON.stringify(args || {}),
    cache: 'no-store'
  });
  if (response.status === 401 && webToken === token) setWebToken(null);
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || `Request failed (${response.status}).`);
  return result;
}
const $ = (id) => document.getElementById(id);
const say = (el, value, cls = '') => {
  if (el.textContent !== value) el.textContent = value;
  if (el.className !== cls) el.className = cls;
};
const feedback = (id, value, cls) => {
  say($(id), value, cls);
  $(id).hidden = !value;
};
const views = desktopTransport ? ['hosting', 'remote', 'enroll', 'kup'] : ['hosting', 'remote', 'enroll'];
let view;
function showView(focus) {
  const requested = location.hash.slice(1);
  view = views.includes(requested) ? requested : 'hosting';
  for (const id of views) $(id).hidden = id !== view;
  for (const link of document.querySelectorAll('nav a')) {
    if (link.hash === '#' + view) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (view !== 'remote') hidePassword();
  if (view !== 'hosting') clearBarkupOffer();
  if (focus) $(view + '-title').focus();
}
window.addEventListener('hashchange', () => showView(true));
for (const link of document.querySelectorAll('nav a')) {
  link.addEventListener('click', (event) => {
    if (link.hash === location.hash) {
      event.preventDefault();
      showView(true);
    }
  });
}

function sidecarText(s) {
  if (!s || s.state === 'stopped') return ['Stopped', ''];
  if (s.state === 'not-enrolled') return ['Waiting for device', ''];
  if (s.state === 'running') return s.responding ? ['Running', 'ok'] : ['Starting…', ''];
  return s.last_exit ? ['Restarting…', 'bad'] : ['Starting…', ''];
}

const encryptedPush = 'Encrypted CollieSocket';
const legacyPush = 'Legacy MollySocket';
const unknownPush = 'Push type unverified';

function modeText(device) {
  if (device.mode === 'legacy_unkeyed') return legacyPush;
  return /^encrypted_v[1-4]$/.test(device.mode) ? encryptedPush : unknownPush;
}

let lastDevices;
function showDevices(st) {
  const devices = st?.devices || [];
  const list = $('devices-list');
  const empty = $('devices-empty');
  empty.hidden = devices.length > 0;
  const text = !st ? 'Start background services in Overview to view devices.'
    : st.devices_verified ? 'No devices paired.'
    : 'Pack could not verify the devices yet.';
  say(empty, text);
  list.hidden = devices.length === 0;
  const active = devices.filter(d => d.active === true);
  const modes = new Set(active.map(modeText));
  const encrypted = modes.has(encryptedPush);
  const legacy = modes.has(legacyPush);
  const incomplete = modes.has(unknownPush) || devices.some(d => d.active == null)
    || (st?.devices_verified === false && (st.enrolled || devices.length > 0));
  const known = encrypted && legacy ? 'Mixed encrypted and legacy push'
    : encrypted ? encryptedPush : legacy ? legacyPush : '';
  feedback('relay-mode', incomplete ? (known ? `${known} · Some devices unverified` : unknownPush) : known, 'badge');
  $('legacy-push-note').hidden = !legacy;
  const key = JSON.stringify(devices);
  if (key === lastDevices) return;
  lastDevices = key;
  const endpoints = $('relay-endpoints');
  const origins = [...new Set(active.map(d => d.endpoint_origin || 'Push server unverified'))];
  endpoints.replaceChildren();
  endpoints.hidden = origins.length === 0;
  for (const origin of origins) {
    const item = document.createElement('li');
    item.textContent = origin;
    endpoints.append(item);
  }
  list.replaceChildren();
  const multipleAccounts = new Set(devices.map(d => d.account_id).filter(Boolean)).size > 1;
  for (const device of devices) {
    const item = document.createElement('li');
    const heading = document.createElement('div');
    heading.className = 'row';
    const title = document.createElement('strong');
    const role = device.is_primary === true ? 'Primary' : device.is_primary === false ? 'Linked' : '';
    title.textContent = device.label || device.instance || (role ? `${role} phone` : 'Existing device');
    const badge = document.createElement('span');
    badge.className = 'badge';
    badge.textContent = modeText(device);
    heading.append(title, badge);
    const endpoint = document.createElement('p');
    const activity = { revoked: 'Revoked', stale: 'Stale', provider_rejected: 'Provider rejected' }[device.state]
      || (device.active === true ? 'Active' : device.active === false ? 'Inactive' : 'Activity unverified');
    endpoint.textContent = [role, activity, device.endpoint_origin].filter(Boolean).join(' · ');
    item.append(heading, endpoint);
    if (device.account_id && multipleAccounts) {
      const account = document.createElement('p');
      account.className = 'note';
      account.textContent = `Account ${device.account_id}`;
      item.append(account);
    }
    if (device.mode === 'encrypted_v4' && device.active === true && device.account_id && device.receiver_id) {
      const revoke = document.createElement('button');
      revoke.className = 'secondary device-revoke';
      revoke.type = 'button';
      revoke.textContent = 'Revoke';
      revoke.setAttribute('aria-label', `Revoke ${title.textContent}`);
      revoke.addEventListener('click', async () => {
        if (!window.confirm(`Revoke push access for ${title.textContent}?`)) return;
        revoke.disabled = true;
        feedback('devices-result', '');
        try {
          await invoke('enrollment_revoke', { accountId: device.account_id, receiverId: device.receiver_id });
          feedback('devices-result', `Push access revoked for ${title.textContent}.`, 'ok');
          await refreshHosting();
        } catch {
          feedback('devices-result', 'Could not revoke push access. Refresh the device list and try again.', 'bad');
        } finally { revoke.disabled = false; }
      });
      item.append(revoke);
    }
    list.append(item);
  }
}

let hosting;
let hostingBusy = false;
let hostingPoll = false;

function showHosting(st) {
  hosting = st;
  const remote = st?.remote;
  const local = st?.local_provider_enabled;
  say($('colliesocket'), ...sidecarText(st?.colliesocket));
  say($('whistle'), local ? (st.whistle.responding ? 'Ready' : sidecarText(st.whistle)[0]) : 'Off');
  const whistleStatuses = [];
  if (remote) whistleStatuses.push(`Public on :18081${remote.provider.responding ? '' : ` · ${sidecarText(remote.provider)[0]}`}`);
  if (local) whistleStatuses.push(`Local KDE on :18080${st.whistle.responding ? '' : ` · ${sidecarText(st.whistle)[0]}`}`);
  say($('whistle-summary'), whistleStatuses.join(' / ') || 'Off');

  const provider = {
    this_computer: 'This computer',
    external: 'External provider',
    different_origin: 'Different push server',
    public_unavailable: 'Public server starting or unavailable',
    no_active_device: 'Waiting for device',
    unverified: 'Push server unverified'
  };
  $('provider-route').textContent = st ? provider[st.phone_provider] || 'Push server unverified' : 'Supervisor stopped';
  const policyNote = remote?.endpoint_policy === 'allow_external'
    ? 'The relay permits external providers subject to its configuration.'
    : 'Pack sends only to its own public push server. Set ntfy to the Pack URL and pair again, or allow external push providers.';
  let warning = '';
  if (remote && st.phone_provider === 'different_origin') {
    warning = `At least one phone is set up to receive push from a server other than ${remote.public_url}. ${policyNote}`;
  } else if (remote && st.phone_provider === 'unverified' && st.enrolled) {
    warning = `Pack cannot verify whether the phone is set up to receive push from ${remote.public_url}.`;
  }
  $('provider-warning').textContent = warning;
  $('provider-warning').hidden = !warning;

  const customize = (id, visible, label) => {
    $(id).hidden = !visible;
    $(id).textContent = label;
  };
  customize('relay-toggle', !!st, st?.relay_enabled ? 'Pause relay' : 'Enable relay');
  customize('local-toggle', !!st, local ? 'Turn off local provider' : 'Turn on local provider');
  customize('start-stop', desktopTransport || !!webToken, st ? 'Stop background services' : 'Start background services');
  $('background-state').textContent = !desktopTransport && !webToken
    ? 'Enter the session token to manage background services.'
    : st ? 'Hosting continues when you close this window.' : 'Background services are stopped.';
  if (desktopTransport) showBarkup(st);
  showDevices(st);
  showRemote(remote, !!st);
  updatePairingControls();
  updateKupControls();
}

let barkupPairing = false;
let barkupExpiry = 0;
let barkupPid;
let barkupRequest = 0;

function clearBarkupOffer() {
  barkupRequest++;
  barkupExpiry = 0;
  $('barkup-payload').value = '';
  $('barkup-offer').hidden = true;
}

function showBarkup(st) {
  const barkup = st?.barkup;
  const ready = barkup?.service?.responding === true;
  const [label, style] = !st ? ['Start background services to manage Barkup.', '']
    : !barkup ? ['Restart background services to manage Barkup.', '']
    : !barkup.enabled ? ['Off', '']
    : ready ? ['Ready on this computer', 'ok']
    : !barkup.service ? ['Could not start', 'bad']
    : sidecarText(barkup.service);
  say($('barkup-status'), ...(!barkup || barkup.available ? [label, style] : ['Barkup executable is unavailable.', 'bad']));
  $('barkup-location').hidden = !barkup;
  $('barkup-path').textContent = barkup?.data_dir || '';
  $('barkup-toggle').textContent = barkup?.enabled ? 'Disable Barkup' : 'Enable Barkup';
  $('barkup-toggle').disabled = hostingBusy || barkupPairing || !(barkup?.enabled || barkup?.available);
  $('barkup-pair').hidden = !barkup?.enabled;
  if (!ready || (barkupPid !== undefined && barkupPid !== barkup?.service?.pid)) clearBarkupOffer();
  barkupPid = barkup?.service?.pid;
  $('barkup-pair').disabled = hostingBusy || barkupPairing || !ready || barkupExpiry > Date.now();
}

function updateBarkupClock() {
  if (!barkupExpiry) return;
  const remaining = Math.ceil((barkupExpiry - Date.now()) / 1000);
  if (remaining <= 0) {
    clearBarkupOffer();
    showBarkup(hosting);
    feedback('barkup-message', 'Pairing offer expired. Create a new offer when ready.');
    return;
  }
  $('barkup-expiry').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}

$('barkup-toggle').addEventListener('click', () => {
  clearBarkupOffer();
  hostAction($('barkup-toggle'), 'barkup-message', 'set_barkup', { enabled: !hosting?.barkup?.enabled });
});
$('barkup-pair').addEventListener('click', async () => {
  barkupPairing = true;
  showBarkup(hosting);
  const request = ++barkupRequest;
  feedback('barkup-message', '');
  try {
    const offer = await invoke('barkup_pair_create');
    if (request !== barkupRequest || view !== 'hosting' || !hosting?.barkup?.service?.responding) return;
    const expiry = Date.parse(offer.expires_at);
    if (!Number.isFinite(expiry) || expiry <= Date.now()) throw new Error('Invalid expiry');
    barkupExpiry = expiry;
    $('barkup-payload').value = JSON.stringify(offer);
    $('barkup-offer').hidden = false;
    updateBarkupClock();
  } catch {
    if (request === barkupRequest) feedback('barkup-message', 'Could not create the pairing offer. Check that Barkup is ready and try again.', 'bad');
  } finally {
    barkupPairing = false;
    showBarkup(hosting);
  }
});
$('barkup-copy').addEventListener('click', async () => {
  updateBarkupClock();
  if (!barkupExpiry) return;
  const payload = $('barkup-payload');
  try {
    await navigator.clipboard.writeText(payload.value);
    feedback('barkup-message', 'Pairing offer copied. Paste it into your local backup client.', 'ok');
  } catch {
    payload.focus();
    payload.select();
    feedback('barkup-message', 'Copy the selected pairing offer using your keyboard.');
  }
});

async function refreshHosting() {
  if (hostingBusy || hostingPoll) return;
  hostingPoll = true;
  try {
    const st = await invoke('supervisor_status');
    if (!hostingBusy) showHosting(st);
  } catch {
    if (!hostingBusy) showHosting(null);
  } finally { hostingPoll = false; }
}

async function hostAction(button, message, command, args) {
  if (hostingBusy) return;
  hostingBusy = true;
  button.disabled = true;
  feedback(message, '');
  try {
    const st = await invoke(command, args);
    if (st) showHosting(st);
  } catch (error) {
    feedback(message, String(error), 'bad');
  } finally {
    button.disabled = false;
    hostingBusy = false;
    if (desktopTransport) showBarkup(hosting);
    refreshHosting();
  }
}
$('relay-toggle').addEventListener('click', ({ currentTarget }) => {
  if (hosting) hostAction(currentTarget, 'services-message', 'set_relay', { enabled: !hosting.relay_enabled });
});
$('local-toggle').addEventListener('click', ({ currentTarget }) => {
  if (hosting) hostAction(currentTarget, 'kup-message', 'set_local_provider', { enabled: !hosting.local_provider_enabled });
});
$('start-stop').addEventListener('click', ({ currentTarget }) => {
  hostAction(currentTarget, 'services-message', hosting ? 'stop_hosting' : 'start_hosting');
});

let kup;
let kupBusy = false;
let kupPoll = false;
function providerText(details) {
  if (!details?.provider) return 'No provider selected';
  const settings = [details.url, details.url && details.auth_method && `auth: ${details.auth_method}`].filter(Boolean);
  return settings.length ? `${details.provider} (${settings.join(', ')})` : details.provider;
}
function updateKupControls() {
  $('kup-local-endpoint').hidden = !hosting?.whistle?.responding;
  $('kup-local-warning').hidden = kup?.state !== 'ours' || !!hosting?.local_provider_enabled;
}
function showKup(k) {
  kup = k;
  const unavailable = k.state === 'not_running' || k.state === 'error';
  const text = k.state === 'not_running' ? 'Enable Push notifications in KDE System Settings.'
    : k.state === 'error' ? 'KDE provider status unavailable.'
    : providerText(k.current);
  say($('kup-text'), text, unavailable ? 'bad' : '');
  $('kup-switch').hidden = unavailable || k.state === 'ours' || !!k.saved;
  $('kup-restore').hidden = !k.saved;
  $('kup-restore').disabled = unavailable || kupBusy;
  $('kup-saved').hidden = !k.saved;
  $('kup-saved').textContent = k.saved ? `Saved provider — ${providerText(k.saved)}` : '';
  $('kup-restore').textContent = k.saved?.url ? `Restore ${k.saved.url}` : 'Restore previous provider';
  updateKupControls();
}
async function refreshKup() {
  if (kupBusy || kupPoll || view !== 'kup') return;
  kupPoll = true;
  try {
    const status = await invoke('kup_status');
    if (!kupBusy) {
      showKup(status);
      if (status.message) feedback('kup-message', status.message, 'bad');
    }
  } catch {
    if (!kupBusy) showKup({ state: 'error' });
  } finally { kupPoll = false; }
}
async function changeKup(command, args) {
  if (kupBusy) return;
  kupBusy = true;
  feedback('kup-message', '');
  $('kup-set').disabled = $('kup-restore').disabled = $('local-toggle').disabled = true;
  try {
    const result = await invoke(command, args);
    showKup(result);
    if (result.message) feedback('kup-message', result.message, 'bad');
    else if (result.state === 'not_running') feedback('kup-message', 'KDE Push notifications are unavailable.', 'bad');
    else feedback('kup-message', command === 'kup_restore' ? 'Previous provider restored.' : 'KDE switched to Pack.', 'ok');
  } catch (e) {
    feedback('kup-message', String(e), 'bad');
  } finally {
    kupBusy = false;
    $('kup-set').disabled = $('local-toggle').disabled = false;
    if (kup) showKup(kup);
    refreshHosting();
  }
}
$('kup-set').addEventListener('click', () => changeKup('kup_apply', { revision: kup.revision }));
$('kup-restore').addEventListener('click', () => changeKup('kup_restore'));

async function refreshBackground() {
  if (view !== 'kup') return;
  try {
    const b = await invoke('background_status');
    if (b.error) say($('bg-text'), `Could not ask the desktop: ${b.error}`, 'bad');
    else if (b.result?.autostart) say($('bg-text'), 'Pack starts when you log in.', 'ok');
    else if (b.result) say($('bg-text'), 'Start at login is off.');
    else say($('bg-text'), 'Start at login status is unknown.');
  } catch { say($('bg-text'), 'Desktop settings unavailable.', 'bad'); }
}
$('bg-ask').addEventListener('click', async ({ currentTarget }) => {
  currentTarget.disabled = true;
  say($('bg-text'), 'Asking the desktop…');
  try { await invoke('request_background'); }
  catch { /* Refresh the desktop's reported result. */ }
  finally {
    currentTarget.disabled = false;
    if (desktopTransport) refreshBackground();
  }
});

let editingRoute = false;
let shownRemoteUrl = null;
let tunsKeyLoaded = false;
let tunsKeyLoading = false;
const routeKind = () => document.querySelector('input[name="route"]:checked')?.value;
function tunsPreview() {
  const u = $('tuns-user').value.trim().toLowerCase() || 'user';
  const n = $('tuns-name').value.trim().toLowerCase() || 'collie';
  $('tuns-preview').textContent = `https://${u}-${n}.tuns.sh`;
}
async function loadTunsKey() {
  if (tunsKeyLoaded || tunsKeyLoading) return;
  tunsKeyLoading = true;
  try {
    $('tuns-key').textContent = await invoke('tuns_ssh_key');
    tunsKeyLoaded = true;
  } catch (e) { $('tuns-key').textContent = `Could not load the SSH key: ${e}`; }
  finally { tunsKeyLoading = false; }
}
function showRouteFields() {
  const kind = routeKind();
  for (const panel of document.querySelectorAll('[data-route]')) panel.hidden = panel.dataset.route !== kind;
  $('route-policy').hidden = !kind;
  $('remote-save').disabled = !kind;
  tunsPreview();
  if (kind === 'tuns') loadTunsKey();
}
function tunnelText(r) {
  if (!r.tunnel) return r.route.kind === 'funnel' ? ['Managed by Tailscale on this computer', ''] : ['Managed outside Pack', ''];
  if (r.tunnel.state === 'running') return ['Process running · check reachability below', ''];
  return r.tunnel.last_exit ? [`Reconnecting · ${r.tunnel.last_exit}`, 'bad'] : ['Starting…', ''];
}
function showRemote(r, online) {
  const providerReady = r?.provider.responding === true;
  for (const node of document.querySelectorAll('[data-public-provider]')) node.hidden = !providerReady;
  if (!providerReady) hidePassword();
  const changed = r?.public_url !== shownRemoteUrl;
  if (changed) {
    shownRemoteUrl = r?.public_url;
    feedback('remote-check-msg', '');
    hidePassword();
  }
  if (r) {
    $('remote-url').textContent = r.public_url;
    $('remote-tls').textContent = r.tls_ends;
    $('remote-policy').textContent = r.endpoint_policy === 'allow_external' ? 'External providers allowed by relay configuration' : 'Pack’s public push server only';
    say($('remote-provider'), ...sidecarText(r.provider));
    say($('remote-tunnel'), ...tunnelText(r));
  }
  $('remote-current').hidden = !r || editingRoute;
  $('remote-form').hidden = !online || (!!r && !editingRoute);
  $('remote-cancel').hidden = !r;
  $('remote-save').textContent = r ? 'Save public server settings' : 'Enable public server';
  if (!online) feedback('remote-msg', 'Start background services in Overview to configure public access.');
  if (online && $('remote-msg').textContent.startsWith('Start background services')) feedback('remote-msg', '');
}
for (const radio of document.querySelectorAll('input[name="route"]')) radio.addEventListener('change', showRouteFields);
$('tuns-user').addEventListener('input', tunsPreview);
$('tuns-name').addEventListener('input', tunsPreview);
$('remote-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  if (hostingBusy) return;
  const kind = routeKind();
  if (!kind) return;
  const route = { kind };
  let cloudflareToken = null;
  if (kind === 'tuns') { route.user = $('tuns-user').value; route.name = $('tuns-name').value; }
  if (kind === 'cloudflare') { route.hostname = $('cf-host').value; cloudflareToken = $('cf-token').value || null; }
  if (kind === 'funnel') route.hostname = $('funnel-host').value;
  if (kind === 'url') route.url = $('url-value').value;
  const endpointPolicy = $('allow-external').checked ? 'allow_external' : 'self_hosted_only';
  hostingBusy = true;
  $('remote-save').disabled = true;
  feedback('remote-msg', 'Saving public access settings…');
  try {
    const st = await invoke('set_route', { route, cloudflareToken, endpointPolicy });
    $('cf-token').value = '';
    editingRoute = false;
    showHosting(st);
    feedback('remote-msg', 'Public server enabled. Check it from outside before configuring your phone.', 'ok');
  } catch (e) { feedback('remote-msg', `Could not save settings: ${e}`, 'bad'); }
  finally {
    hostingBusy = false;
    $('remote-save').disabled = false;
    refreshHosting();
  }
});
$('remote-check').addEventListener('click', async ({ currentTarget }) => {
  currentTarget.disabled = true;
  const url = shownRemoteUrl;
  feedback('remote-check-msg', 'Checking from outside…');
  try {
    const check = await invoke('check_route');
    if (url === shownRemoteUrl) feedback('remote-check-msg', check.detail, check.reachable && check.subscribers_need_token ? 'ok' : 'bad');
  } catch (e) {
    if (url === shownRemoteUrl) feedback('remote-check-msg', `Check failed: ${e}`, 'bad');
  } finally { currentTarget.disabled = false; }
});
$('remote-change').addEventListener('click', () => {
  const config = hosting?.remote;
  if (!config) return;
  const route = config.route;
  document.querySelector(`input[name="route"][value="${route.kind}"]`).checked = true;
  $('allow-external').checked = config.endpoint_policy === 'allow_external';
  if (route.kind === 'tuns') { $('tuns-user').value = route.user; $('tuns-name').value = route.name; }
  if (route.kind === 'cloudflare') $('cf-host').value = route.hostname;
  if (route.kind === 'funnel') $('funnel-host').value = route.hostname;
  if (route.kind === 'url') $('url-value').value = route.url;
  editingRoute = true;
  hidePassword();
  feedback('remote-msg', '');
  showRemote(config, true);
  showRouteFields();
  document.querySelector('input[name="route"]:checked').focus();
});
$('remote-cancel').addEventListener('click', () => {
  editingRoute = false;
  $('cf-token').value = '';
  feedback('remote-msg', '');
  showRemote(hosting?.remote, !!hosting);
  $('remote-change').focus();
});
$('remote-clear').addEventListener('click', async ({ currentTarget }) => {
  await hostAction(currentTarget, 'remote-msg', 'clear_route');
  if (hosting && !hosting.remote) {
    $('allow-external').checked = false;
    feedback('remote-msg', 'Public server is off. Configure ntfy with a reachable server if your phone was using it.');
  }
});

let passwordRequest = 0;
function hidePassword() {
  passwordRequest++;
  $('phone-password').textContent = '••••••';
  $('phone-password-show').textContent = 'Show';
  $('phone-password-show').setAttribute('aria-label', 'Show subscriber password');
}
$('phone-password-show').addEventListener('click', async ({ currentTarget }) => {
  if (currentTarget.textContent === 'Hide') { hidePassword(); return; }
  const request = ++passwordRequest;
  try {
    const login = await invoke('phone_login');
    if (login && request === passwordRequest && view === 'remote' && hosting?.remote?.provider.responding) {
      $('phone-password').textContent = login.password;
      currentTarget.textContent = 'Hide';
      currentTarget.setAttribute('aria-label', 'Hide subscriber password');
    }
  } catch (e) { feedback('remote-msg', `Could not read the subscriber password: ${e}`, 'bad'); }
});

let pairingSession = null;
let pairingRequestBytes = null;
let pairingPoll = false;
let pairingBusy = false;
let pairingAccounts = [];
function drawPairingQr(size, path) {
  const svg = $('pair-qr');
  const quiet = 4;
  svg.setAttribute('viewBox', `${-quiet} ${-quiet} ${size + quiet * 2} ${size + quiet * 2}`);
  const shape = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  shape.setAttribute('d', path);
  shape.setAttribute('fill', '#000');
  svg.replaceChildren(shape);
}
function updatePairingControls() {
  const remote = hosting?.remote;
  const canUseExternal = !remote || remote.endpoint_policy === 'allow_external';
  const managedPushReady = remote?.provider.responding === true;
  const text = !hosting ? 'Start background services in Overview to pair a phone.'
    : !canUseExternal && !managedPushReady ? 'Wait for the public push server in Push Server & Public Access, then pair your phone.'
    : canUseExternal ? 'Set up ntfy with a reachable HTTPS push server on your phone. Pair on the same trusted private network.'
    : 'Pair on the same trusted private network.';
  say($('pair-readiness'), text);
  $('pair-provider-setup').hidden = !managedPushReady;
  $('pair-push-origin').textContent = managedPushReady ? remote.public_url : '';
  $('pair-new').textContent = pairingSession?.intent === 'pair_bridge' ? 'New QR' : 'Pair phone';
  $('pair-new').disabled = pairingBusy || !hosting || (!canUseExternal && !managedPushReady);
  const accounts = [...new Set((hosting?.devices || [])
    .filter(d => d.active === true && d.device_id >= 2 && d.device_id <= 2147483647
      && d.account_id && /^encrypted_v[1-4]$/.test(d.mode))
    .map(d => d.account_id))];
  const accountSelect = $('pair-account');
  if (accounts.join(',') !== pairingAccounts.join(',')) {
    const previous = accountSelect.value;
    accountSelect.replaceChildren(new Option('Select an account', ''), ...accounts.map(id => new Option(id, id)));
    accountSelect.value = accounts.length === 1 ? accounts[0] : accounts.includes(previous) ? previous : '';
    pairingAccounts = accounts;
  }
  $('pair-account-field').hidden = accounts.length < 2;
  $('pair-linked-row').hidden = accounts.length === 0;
  $('pair-linked').disabled = $('pair-new').disabled || !accountSelect.value;
  $('pair-submit').disabled = pairingBusy || !pairingSession || !pairingRequestBytes?.length;
  $('pair-request').disabled = pairingBusy || !pairingSession;
  $('pair-cancel').hidden = !pairingSession;
  $('pair-cancel').disabled = pairingBusy;
}
function retirePairing() {
  pairingSession = null;
  pairingRequestBytes = null;
  $('pair-request').value = '';
  $('pair-fallback').open = false;
  $('pair-fallback').hidden = true;
  $('pair-qr').replaceChildren();
  $('pair-box').hidden = true;
  $('pair-route-help').hidden = true;
}
function pairingErrorText(error, fallback) {
  const code = typeof error === 'string' ? error : error?.message;
  switch (code) {
    case 'session_expired': return 'This QR expired. Create a new QR and scan it in Collie IM.';
    case 'invalid_session': return 'This QR is no longer available. Create a new QR and scan it in Collie IM.';
    case 'session_consumed': return 'This QR was already used. Check Authorized devices before pairing again.';
    case 'epoch_conflict':
    case 'idempotency_conflict':
    case 'invalid_enrollment':
      return 'CollieSocket rejected this pairing request. Scan a new QR in Collie IM and try again.';
    default: return fallback;
  }
}
async function newPairing(intent) {
  if ($('pair-new').disabled || (intent === 'add_receiver' && $('pair-linked').disabled)) return;
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-msg', 'Creating a single-use QR…');
  feedback('pair-result', '');
  try {
    if (pairingSession) {
      await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
      retirePairing();
    }
    const detail = await invoke('pairing_create', {
      hostLabel: hosting.pairing_host_label || 'This Collie Pack',
      ttlSeconds: 300,
      intent,
      accountId: intent === 'add_receiver' && pairingAccounts.length > 1 ? $('pair-account').value : null
    });
    const offer = detail.offer;
    const transport = JSON.parse(detail.payload_json || detail.offer_json);
    pairingSession = offer;
    drawPairingQr(detail.size, detail.path);
    $('pair-host').textContent = offer.host_label;
    $('pair-provider').textContent = offer.provider_origin ? ` · ${offer.provider_origin}` : '';
    $('pair-box').hidden = false;
    $('pair-route-help').hidden = false;
    feedback('pair-msg', 'Scan in Collie IM under Settings → Notifications → Configure UnifiedPush, then tap Pair. Keep this QR private.', 'ok');
    $('pair-route-help').textContent = transport.submit_url
      ? 'If the phone can’t reach Pack, connect both devices to the same trusted private network, or paste the request from Collie IM.'
      : 'Pack could not open a pairing address. Connect both devices to the same trusted private network for automatic pairing, or paste the request from Collie IM.';
    updatePairingClock();
  } catch (error) {
    feedback('pair-msg', pairingErrorText(error, 'Could not create a QR. Check that background services are running and try again.'), 'bad');
  }
  finally { pairingBusy = false; updatePairingControls(); }
}
function updatePairingClock() {
  if (!pairingSession) return;
  const remaining = Math.max(0, pairingSession.expires_at - Math.floor(Date.now() / 1000));
  $('pair-box').hidden = remaining === 0;
  $('pair-route-help').hidden = remaining === 0;
  $('pair-fallback').hidden = remaining === 0;
  if (remaining === 0) {
    pairingRequestBytes = null;
    $('pair-request').value = '';
    $('pair-submit').disabled = true;
  }
  $('pair-countdown').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}
function showPaired(device, pasted = false, warning) {
  const result = pasted ? 'Pairing request accepted. Check Collie IM on your phone.'
    : pairingSession?.intent === 'add_receiver' ? 'Linked device paired.' : 'Phone paired.';
  const status = ['encrypted_v3', 'encrypted_v4'].includes(device?.mode)
    ? `${modeText(device)} · ${device.endpoint_origin || 'Push server unverified'}.`
    : 'Device status could not yet be verified.';
  const saveWarning = warning ? 'Pack could not save its local pairing status. Check Authorized devices.' : '';
  feedback('pair-result', [result, status, saveWarning].filter(Boolean).join(' '), 'ok');
  retirePairing();
  updatePairingControls();
  feedback('pair-msg', '');
  void refreshHosting();
}
async function refreshPairing() {
  if (!pairingSession || pairingBusy || pairingPoll || view !== 'enroll') return;
  const session = pairingSession;
  pairingPoll = true;
  try {
    const { state, enrollment: device } = await invoke('pairing_status', { sessionId: session.session_id });
    if (session === pairingSession && !pairingBusy && state === 'consumed') {
      showPaired(device);
    } else if (session === pairingSession && !pairingBusy && state && state !== 'active') {
      retirePairing();
      updatePairingControls();
      feedback('pair-msg', state === 'expired'
        ? pairingErrorText('session_expired')
        : 'This QR is no longer available. Create a new QR to try again.', 'bad');
    }
  } catch { /* The active offer remains visible; the next poll can recover. */ }
  finally { pairingPoll = false; }
}
$('pair-new').addEventListener('click', () => newPairing('pair_bridge'));
$('pair-linked').addEventListener('click', () => newPairing('add_receiver'));
$('pair-account').addEventListener('change', updatePairingControls);
$('pair-cancel').addEventListener('click', async () => {
  if (pairingBusy || !pairingSession) return;
  pairingBusy = true;
  updatePairingControls();
  try {
    await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
    retirePairing();
    feedback('pair-msg', 'Pairing cancelled.');
  } catch (error) {
    feedback('pair-msg', pairingErrorText(error, 'Could not cancel this QR. Try again or wait for it to expire.'), 'bad');
  }
  finally { pairingBusy = false; updatePairingControls(); }
});
$('pair-request').addEventListener('input', ({ currentTarget }) => {
  pairingRequestBytes = currentTarget.value.length <= 11264 ? new TextEncoder().encode(currentTarget.value) : null;
  if (pairingRequestBytes?.length > 11264) pairingRequestBytes = null;
  feedback('pair-result', currentTarget.value && !pairingRequestBytes ? 'This pairing request is too long. Copy only the request from Collie IM.' : '', 'bad');
  updatePairingControls();
});
$('pair-submit').addEventListener('click', async () => {
  if ($('pair-submit').disabled) return;
  let sessionId;
  try {
    sessionId = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(pairingRequestBytes))?.session_id;
  } catch {
    feedback('pair-result', 'Paste the pairing request from Collie IM.', 'bad');
    return;
  }
  if (sessionId !== pairingSession.session_id) {
    feedback('pair-result', 'This request is for a different QR. Scan the current QR in Collie IM.', 'bad');
    return;
  }
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-result', 'Verifying pairing request…');
  let bytes = '';
  for (const byte of pairingRequestBytes) bytes += String.fromCharCode(byte);
  try {
    const result = await invoke('pairing_submit', { requestBase64: btoa(bytes) });
    if (typeof result.receipt_json !== 'string') throw new Error('CollieSocket returned no pairing receipt.');
    showPaired(result.enrollment, true, result.warning);
  } catch (error) {
    feedback('pair-result', pairingErrorText(error, 'Could not accept this pairing request. Copy it again from Collie IM or scan a new QR.'), 'bad');
  } finally {
    pairingBusy = false;
    updatePairingControls();
  }
});

function tick() {
  refreshHosting();
  updatePairingClock();
  refreshPairing();
  if (desktopTransport) {
    updateBarkupClock();
    refreshKup();
    if (!$('bg-ask').disabled) refreshBackground();
  }
}
window.addEventListener('hashchange', tick);
showView(false);
tick();
setInterval(tick, 2000);
