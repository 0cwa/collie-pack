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
  let payload = args || {};
  if (command === 'import_enrollment') {
    const picker = document.createElement('input');
    picker.type = 'file';
    picker.accept = '.json,application/json';
    const file = await new Promise((resolve) => {
      picker.addEventListener('change', () => resolve(picker.files?.[0] || null), { once: true });
      picker.addEventListener('cancel', () => resolve(null), { once: true });
      picker.click();
    });
    if (!file) return { outcome: 'cancelled' };
    if (file.size > 8192) throw new Error('The file is too large to be an enrollment.');
    const bytes = new Uint8Array(await file.arrayBuffer());
    let binary = '';
    for (const byte of bytes) binary += String.fromCharCode(byte);
    payload = { contents_base64: btoa(binary) };
  }
  const response = await fetch(`/api/${encodeURIComponent(command)}`, {
    method: 'POST',
    headers: { 'Authorization': `Bearer ${token}`, 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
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

function modeText(device) {
  switch (device.mode) {
    case 'legacy_unkeyed': return 'Legacy Unkeyed';
    case 'encrypted_v4': return 'Encrypted v4';
    case 'encrypted_v3': return 'Encrypted v3';
    case 'encrypted_v2': return 'Encrypted v2 · RFC 8291';
    case 'encrypted_v1': return 'Encrypted v1 · RFC 8291';
    default: return 'Mode unverified';
  }
}

let lastDevices;
function showDevices(st) {
  const devices = st?.devices || [];
  const list = $('devices-list');
  const empty = $('devices-empty');
  empty.hidden = devices.length > 0;
  const text = !st ? 'Start background services to read enrollments.'
    : st.devices_verified ? 'No devices enrolled.'
    : 'This relay cannot verify its enrollments yet.';
  say(empty, text);
  list.hidden = devices.length === 0;
  const active = devices.filter(d => d.active === true || d.active == null);
  const modes = [...new Set(active.map(modeText))];
  $('relay-mode').hidden = modes.length === 0;
  $('relay-mode').textContent = modes.length > 1 ? 'Mixed enrollment modes' : modes[0] || '';
  const key = JSON.stringify(devices);
  if (key === lastDevices) return;
  lastDevices = key;
  const endpoints = $('relay-endpoints');
  const origins = [...new Set(active.map(d => d.endpoint_origin || 'Endpoint origin unverified'))];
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
    title.textContent = device.label || device.instance || (role ? `${role} phone` : 'Imported enrollment');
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
        } catch (error) {
          feedback('devices-result', `Could not revoke push access: ${error}`, 'bad');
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
  say($('whistle'), local ? sidecarText(st.whistle)[0] : 'Off');
  const whistleStatuses = [];
  if (remote) whistleStatuses.push(`Public on :18081${remote.provider.responding ? '' : ` · ${sidecarText(remote.provider)[0]}`}`);
  if (local) whistleStatuses.push(`Local KDE on :18080${st.whistle.responding ? '' : ` · ${sidecarText(st.whistle)[0]}`}`);
  say($('whistle-summary'), whistleStatuses.join(' / ') || 'Off');

  const provider = {
    this_computer: 'This computer',
    external: 'External provider',
    different_origin: 'Endpoint differs',
    public_unavailable: 'Public server starting or unavailable',
    no_active_device: 'Waiting for device',
    unverified: 'Endpoint unverified'
  };
  $('provider-route').textContent = st ? provider[st.phone_provider] || 'Endpoint unverified' : 'Supervisor stopped';
  const policyNote = remote?.endpoint_policy === 'allow_external'
    ? 'The relay permits external providers subject to its configuration.'
    : 'The current relay policy blocks sends to the other origin. Reconfigure ntfy and update the enrollment, or explicitly allow external providers.';
  let warning = '';
  if (remote && st.phone_provider === 'different_origin') {
    warning = `An active device uses an endpoint outside ${remote.public_url}. ${policyNote}`;
  } else if (remote && st.phone_provider === 'unverified' && st.enrolled) {
    warning = `Pack cannot verify whether the enrolled endpoint matches ${remote.public_url}.`;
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
  showEnrollmentSetup(st);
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
  const auth = `auth: ${details.auth_method || 'unknown'}`;
  return `${details.provider} (${details.url ? details.url + ', ' : ''}${auth})`;
}
function updateKupControls() {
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
  $('kup-set').textContent = `Switch from ${k.current?.url || k.current?.provider || 'no provider'} to http://127.0.0.1:18080`;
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
  const changed = r?.public_url !== shownRemoteUrl;
  if (changed) {
    shownRemoteUrl = r?.public_url;
    feedback('remote-check-msg', '');
    hidePassword();
  }
  if (r) {
    $('remote-url').textContent = r.public_url;
    $('remote-tls').textContent = r.tls_ends;
    $('remote-policy').textContent = r.endpoint_policy === 'allow_external' ? 'External providers allowed by relay configuration' : 'This origin only · up=1 required';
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
    if (login && request === passwordRequest && view === 'remote') {
      $('phone-password').textContent = login.password;
      currentTarget.textContent = 'Hide';
      currentTarget.setAttribute('aria-label', 'Hide subscriber password');
    }
  } catch (e) { feedback('remote-msg', `Could not read the subscriber password: ${e}`, 'bad'); }
});

let setupRoute;
let shownLink;
let phoneLinkBusy = false;
let importingEnrollment = false;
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
  const label = $('pair-host-label');
  if (hosting && !label.dataset.initialized) {
    if (!label.value) label.value = hosting.pairing_host_label || label.placeholder;
    label.dataset.initialized = 'true';
  }
  $('pair-new').disabled = pairingBusy || !hosting || !$('pair-consent').checked;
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
  $('pair-linked').hidden = accounts.length === 0;
  $('pair-linked').disabled = $('pair-new').disabled || !accountSelect.value;
  $('pair-submit').disabled = pairingBusy || !pairingSession || !pairingRequestBytes?.length;
  $('pair-cancel').hidden = !pairingSession;
  $('pair-cancel').disabled = pairingBusy;
  $('pair-request').disabled = $('pair-file').disabled = pairingBusy || !pairingSession;
}
function retirePairing() {
  pairingSession = null;
  pairingRequestBytes = null;
  $('pair-request').value = '';
  $('pair-file').value = '';
  $('pair-offer-json').textContent = '';
  $('pair-offer-json').hidden = $('pair-copy-offer').hidden = true;
  $('pair-qr').replaceChildren();
  $('pair-box').hidden = true;
}
async function newPairing(intent) {
  if (pairingBusy || !hosting || !$('pair-consent').checked) return;
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-msg', 'Creating a fresh single-use offer…');
  try {
    if (pairingSession) {
      await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
      retirePairing();
    }
    const label = $('pair-host-label');
    const detail = await invoke('pairing_create', {
      hostLabel: label.value.trim() || hosting.pairing_host_label || label.placeholder,
      ttlSeconds: 300,
      intent,
      accountId: intent === 'add_receiver' && pairingAccounts.length > 1 ? $('pair-account').value : null
    });
    const payload = detail.payload_json || detail.offer_json;
    $('pair-offer-json').textContent = payload;
    $('pair-offer-json').hidden = $('pair-copy-offer').hidden = false;
    const offer = detail.offer;
    pairingSession = offer;
    drawPairingQr(detail.size, detail.path);
    $('pair-host').textContent = offer.host_label;
    $('pair-provider').textContent = offer.provider_origin || 'Unspecified — chosen in ntfy on your phone';
    $('pair-session').textContent = offer.session_id;
    $('pair-box').hidden = false;
    feedback('pair-result', '');
    const automatic = !!JSON.parse(payload).submit_url;
    feedback('pair-msg', automatic ? 'Waiting for phone to scan and approve…'
      : 'Scan in Collie IM, then share the encrypted request using the option below.', 'ok');
    updatePairingClock();
  } catch (error) { feedback('pair-msg', `Could not create pairing offer: ${error}`, 'bad'); }
  finally { pairingBusy = false; updatePairingControls(); }
}
function updatePairingClock() {
  if (!pairingSession) return;
  const remaining = Math.max(0, pairingSession.expires_at - Math.floor(Date.now() / 1000));
  $('pair-countdown').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}
async function refreshPairing() {
  if (!pairingSession || pairingBusy || pairingPoll || view !== 'enroll') return;
  const session = pairingSession;
  pairingPoll = true;
  try {
    const { state, enrollment: device } = await invoke('pairing_status', { sessionId: session.session_id });
    if (session === pairingSession && !pairingBusy && state === 'consumed') {
      if (['encrypted_v3', 'encrypted_v4'].includes(device?.mode)) {
        feedback('pair-result', `Phone paired. ${modeText(device)} · ${device.endpoint_origin || 'provider origin unverified'}.`, 'ok');
      } else {
        feedback('pair-result', 'Phone paired! Device status could not yet be verified.', 'ok');
      }
      retirePairing();
      updatePairingControls();
      feedback('pair-msg', '');
      void refreshHosting();
    } else if (session === pairingSession && !pairingBusy && state && state !== 'active') {
      retirePairing();
      updatePairingControls();
      feedback('pair-msg', `Pairing session ${state}. Create a new QR to continue.`, state === 'consumed' ? 'ok' : 'bad');
    }
  } catch { /* The active offer remains visible; the next poll can recover. */ }
  finally { pairingPoll = false; }
}
$('pair-new').addEventListener('click', () => newPairing('pair_bridge'));
$('pair-linked').addEventListener('click', () => newPairing('add_receiver'));
$('pair-account').addEventListener('change', updatePairingControls);
$('pair-consent').addEventListener('change', updatePairingControls);
$('pair-cancel').addEventListener('click', async () => {
  if (pairingBusy || !pairingSession) return;
  pairingBusy = true;
  updatePairingControls();
  try {
    await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
    retirePairing();
    feedback('pair-msg', 'Pairing cancelled. Select New QR when ready.');
  } catch (error) { feedback('pair-msg', `Could not cancel the pairing session: ${error}`, 'bad'); }
  finally { pairingBusy = false; updatePairingControls(); }
});
$('pair-request').addEventListener('input', () => {
  const text = $('pair-request').value;
  pairingRequestBytes = text.length <= 11264 ? new TextEncoder().encode(text) : null;
  if (pairingRequestBytes?.length > 11264) pairingRequestBytes = null;
  $('pair-file').value = '';
  if (text && !pairingRequestBytes) feedback('pair-result', 'Sealed request exceeds 11264 bytes.', 'bad');
  updatePairingControls();
});
$('pair-file').addEventListener('change', async ({ currentTarget }) => {
  const file = currentTarget.files?.[0];
  const session = pairingSession;
  pairingRequestBytes = null;
  updatePairingControls();
  try {
    const bytes = file && file.size <= 11264 ? new Uint8Array(await file.arrayBuffer()) : null;
    if (session !== pairingSession || file !== currentTarget.files?.[0]) return;
    pairingRequestBytes = bytes;
    $('pair-request').value = '';
    if (file && !bytes) feedback('pair-result', 'Sealed request exceeds 11264 bytes.', 'bad');
  } catch {
    if (session === pairingSession && file === currentTarget.files?.[0]) {
      feedback('pair-result', 'Could not read the sealed request file.', 'bad');
    }
  } finally { updatePairingControls(); }
});
$('pair-copy-offer').addEventListener('click', async () => {
  try { await navigator.clipboard.writeText($('pair-offer-json').textContent); feedback('pair-msg', 'Exact QR payload copied.', 'ok'); }
  catch { feedback('pair-msg', 'Clipboard unavailable; select the payload in the offline setup details.', 'bad'); }
});
$('pair-submit').addEventListener('click', async () => {
  if (pairingBusy || !pairingSession || !pairingRequestBytes?.length) return;
  let sessionId;
  try { sessionId = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(pairingRequestBytes))?.session_id; }
  catch {
    feedback('pair-result', 'Choose the sealed request JSON from Collie IM.', 'bad');
    return;
  }
  if (sessionId !== pairingSession.session_id) {
    feedback('pair-result', 'This request is for a different QR. Scan the current offer in Collie IM.', 'bad');
    return;
  }
  pairingBusy = true;
  updatePairingControls();
  let binary = '';
  for (const byte of pairingRequestBytes) binary += String.fromCharCode(byte);
  feedback('pair-result', 'Verifying sealed request and importing enrollment…');
  try {
    const result = await invoke('pairing_submit', { requestBase64: btoa(binary) });
    if (typeof result.receipt_json !== 'string') throw new Error('CollieSocket returned no receipt.');
    retirePairing();
    feedback('pair-msg', '');
    const device = result.enrollment;
    const summary = ['encrypted_v3', 'encrypted_v4'].includes(device?.mode)
      ? `${modeText(device)} enrollment imported. Provider ${device.endpoint_origin || 'origin unverified'}.`
      : 'Enrollment imported. Device status could not yet be verified.';
    feedback('pair-result', result.warning ? `${summary} ${result.warning}` : `Phone paired! ${summary}`, 'ok');
    void refreshHosting();
  } catch (error) {
    feedback('pair-result', error?.message || String(error), 'bad');
    void refreshHosting();
  }
  finally { pairingBusy = false; updatePairingControls(); }
});
function updateEnrollmentSteps() {
  const configured = $('distributor-ready').checked && !!hosting;
  $('enroll-link-step').hidden = !configured;
  $('enroll-import-step').hidden = !configured;
  $('enroll-import').disabled = importingEnrollment || !configured || !shownLink || !$('enroll-consent').checked;
  if (configured && view === 'enroll') refreshPhoneLink();
}
function showEnrollmentSetup(st) {
  const remote = st?.remote;
  const key = JSON.stringify([!!st, remote?.public_url, remote?.endpoint_policy]);
  if (setupRoute !== key) {
    setupRoute = key;
    $('distributor-ready').checked = false;
    $('enroll-consent').checked = false;
  }
  $('distributor-ready').disabled = !st;
  $('phone-server').hidden = !remote;
  $('phone-server-external').hidden = !!remote;
  if (remote) {
    $('phone-server-url').textContent = remote.public_url;
    $('phone-external-option').hidden = remote.endpoint_policy !== 'allow_external';
  }
  if (!st) {
    shownLink = null;
    $('link-box').hidden = true;
  }
  updateEnrollmentSteps();
}
async function refreshPhoneLink() {
  if (phoneLinkBusy || shownLink || !hosting || !$('distributor-ready').checked) return;
  phoneLinkBusy = true;
  try {
    const link = await invoke('get_phone_link');
    const svg = $('link-qr');
    const q = 4; // Quiet zone, in modules.
    svg.setAttribute('viewBox', `${-q} ${-q} ${link.size + 2 * q} ${link.size + 2 * q}`);
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    path.setAttribute('d', link.path);
    path.setAttribute('fill', '#000');
    svg.replaceChildren(path);
    $('link-text').textContent = link.link;
    shownLink = link.link;
    $('link-box').hidden = false;
    $('link-msg').hidden = true;
    updateEnrollmentSteps();
  } catch (error) { feedback('link-msg', `Could not show the relay code: ${error}`, 'bad'); }
  finally { phoneLinkBusy = false; }
}
$('distributor-ready').addEventListener('change', updateEnrollmentSteps);
$('enroll-consent').addEventListener('change', updateEnrollmentSteps);
$('enroll-import').addEventListener('click', async () => {
  importingEnrollment = true;
  updateEnrollmentSteps();
  feedback('enroll-msg', 'Choose the enrollment file…');
  try {
    const r = await invoke('import_enrollment');
    const warning = r.cleanup_warning ? ` ${r.cleanup_warning}.` : '';
    if (r.outcome === 'imported') feedback('enroll-msg', `Enrollment imported.${warning}`, 'ok');
    else if (r.outcome === 'failed') feedback('enroll-msg', `Import failed: ${r.error}${warning}`, 'bad');
    else feedback('enroll-msg', '');
  } catch (e) { feedback('enroll-msg', `Import failed: ${e}`, 'bad'); }
  finally {
    importingEnrollment = false;
    updateEnrollmentSteps();
    refreshHosting();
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
