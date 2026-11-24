'use strict';
const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const say = (el, text, cls) => { el.textContent = text; el.className = cls || ''; };

function sidecarText(s) {
  if (!s) return ['not available', 'bad'];
  if (s.state === 'not-enrolled') return ['Waiting for phone setup', ''];
  if (s.state === 'running') {
    return s.responding ? ['Running', 'ok'] : ['Starting…', ''];
  }
  if (s.state === 'restarting') return ['Restarting…', 'bad'];
  return ['Stopped', ''];
}

async function refreshHosting() {
  const startStop = $('start-stop');
  try {
    const st = await invoke('supervisor_status');
    const [w, wc] = sidecarText(st.whistle);
    say($('whistle'), w, wc);
    const [c, cc] = sidecarText(st.colliesocket);
    say($('colliesocket'), c, cc);
    startStop.textContent = 'Stop hosting';
    startStop.dataset.action = 'stop';
    showRemote(st.remote || null, true);
    $('provider-route').textContent = st.remote ? `This computer, via ${new URL(st.remote.public_url).host}` : 'Chosen on your phone';
  } catch (e) {
    say($('whistle'), 'not running', 'bad');
    say($('colliesocket'), 'not running', '');
    startStop.textContent = 'Start hosting';
    startStop.dataset.action = 'start';
    showRemote(null, false);
  }
  startStop.hidden = false;
}

let kupBusy = false;
function showKup(k) {
  const text = $('kup-text'), set = $('kup-set'), restore = $('kup-restore'), confirm = $('kup-confirm');
  confirm.hidden = !k.needs_confirmation;
  set.hidden = k.state === 'ours';
  set.disabled = kupBusy || k.state === 'not_running';
  restore.hidden = !k.can_restore;
  restore.disabled = kupBusy || k.state === 'not_running';
  switch (k.state) {
    case 'ours':
      say(text, k.can_restore ? 'KDE uses Collie Pack.' : 'KDE uses Collie Pack. Change it in System Settings.', 'ok');
      break;
    case 'unset': say(text, 'No KDE push provider is set.'); break;
    case 'other': say(text, `Current provider: ${k.provider}`); break;
    case 'not_running':
      say(text, 'Enable Push notifications in KDE System Settings.', 'bad'); break;
    default: say(text, 'KDE push status is unavailable.', 'bad');
  }
}

async function refreshKup() {
  if (kupBusy || !$('kup-confirm').hidden) return;
  try {
    const status = await invoke('kup_status');
    if (!kupBusy && $('kup-confirm').hidden) showKup(status);
  } catch (e) { if (!kupBusy && $('kup-confirm').hidden) showKup({ state: 'error' }); }
}

async function changeKup(command, args) {
  if (kupBusy) return;
  kupBusy = true;
  const message = $('kup-message');
  message.hidden = true;
  const buttons = ['kup-set', 'kup-restore', 'kup-replace', 'kup-keep'].map($);
  buttons.forEach(button => { button.disabled = true; });
  let result;
  try { result = await invoke(command, args); }
  catch (e) { result = { state: 'error', message: String(e) }; }
  finally {
    kupBusy = false;
    buttons.forEach(button => { button.disabled = false; });
  }
  showKup(result);
  if (result.needs_confirmation) $('kup-replace').focus();
  if (result.message || (command === 'kup_restore' && result.state !== 'not_running')) {
    say(message, result.message || 'Previous provider restored.', result.message ? 'bad' : 'ok');
    message.hidden = false;
  }
}

async function refreshBackground() {
  const b = await invoke('background_status');
  let t;
  if (b.error) t = `Could not ask the desktop: ${b.error}`;
  else if (b.result && b.result.autostart) t = 'Hosting starts when you log in.';
  else if (b.result) t = 'Start at login is off.';
  else if (b.asked) t = 'Start at login status is unknown.';
  else t = 'Asking the desktop...';
  say($('bg-text'), t, b.result && b.result.autostart ? 'ok' : '');
}

$('kup-set').addEventListener('click', () => changeKup('kup_apply', { confirmed: false }));
$('kup-replace').addEventListener('click', () => changeKup('kup_apply', { confirmed: true }));
$('kup-restore').addEventListener('click', () => changeKup('kup_restore'));
$('kup-keep').addEventListener('click', () => { $('kup-confirm').hidden = true; $('kup-set').focus(); refreshKup(); });
$('start-stop').addEventListener('click', async (ev) => {
  ev.target.disabled = true;
  try { await invoke(ev.target.dataset.action === 'stop' ? 'stop_hosting' : 'start_hosting'); } catch (e) { say($('whistle'), String(e), 'bad'); }
  ev.target.disabled = false; refreshHosting();
});
// Reach from anywhere: the public route, its tunnel, and what the phone's ntfy app needs.
let editingRoute = false, remoteBusy = false, shownRemoteUrl = null;
const routeKind = () => document.querySelector('input[name="route"]:checked').value;
function showRouteFields() {
  for (const d of document.querySelectorAll('[data-route]')) d.hidden = d.dataset.route !== routeKind();
  if (routeKind() === 'tuns') loadTunsKey();
  tunsPreview();
}
let tunsKeyLoaded = false;
async function loadTunsKey() {
  if (tunsKeyLoaded) return;
  try { $('tuns-key').textContent = await invoke('tuns_ssh_key'); tunsKeyLoaded = true; }
  catch (e) { $('tuns-key').textContent = `No key yet: ${e}`; }
}
function tunsPreview() {
  const u = $('tuns-user').value.trim().toLowerCase() || 'user', n = $('tuns-name').value.trim().toLowerCase() || 'collie';
  $('tuns-preview').textContent = `https://${u}-${n}.tuns.sh`;
}
function tunnelText(r) {
  if (!r.tunnel) return r.route.kind === 'funnel' ? ['Run by Tailscale on this computer', ''] : ['Run by your server', ''];
  if (r.tunnel.state === 'running') return ['Connected', 'ok'];
  if (r.tunnel.state === 'restarting') return [r.tunnel.last_exit ? `Reconnecting (last exit: ${r.tunnel.last_exit})` : 'Reconnecting…', 'bad'];
  return ['Stopped', ''];
}
function showRemote(r, online) {
  const cur = $('remote-current'), form = $('remote-form');
  $('phone-server').hidden = !r;
  if (!online) { cur.hidden = true; form.hidden = true; say($('remote-msg'), 'Start hosting to set this up.'); $('remote-msg').hidden = false; return; }
  if (!remoteBusy && $('remote-msg').textContent === 'Start hosting to set this up.') $('remote-msg').hidden = true;
  if (r) {
    $('remote-url').textContent = r.public_url;
    $('phone-server-url').textContent = r.public_url;
    $('remote-tls').textContent = r.tls_ends;
    const [t, tc] = tunnelText(r);
    say($('remote-tunnel'), t, tc);
    if (r.public_url !== shownRemoteUrl) { shownRemoteUrl = r.public_url; $('remote-check-msg').hidden = true; hidePassword(); }
  } else { shownRemoteUrl = null; }
  cur.hidden = !r || editingRoute;
  form.hidden = !!r && !editingRoute;
  $('remote-cancel').hidden = !r;
  if (!form.hidden) showRouteFields();
}
for (const radio of document.querySelectorAll('input[name="route"]')) radio.addEventListener('change', showRouteFields);
$('tuns-user').addEventListener('input', tunsPreview);
$('tuns-name').addEventListener('input', tunsPreview);
$('remote-form').addEventListener('submit', async (ev) => {
  ev.preventDefault();
  const kind = routeKind();
  const route = { kind };
  let cloudflareToken = null;
  if (kind === 'tuns') { route.user = $('tuns-user').value; route.name = $('tuns-name').value; }
  if (kind === 'cloudflare') { route.hostname = $('cf-host').value; cloudflareToken = $('cf-token').value || null; }
  if (kind === 'funnel') route.hostname = $('funnel-host').value;
  if (kind === 'url') route.url = $('url-value').value;
  remoteBusy = true; $('remote-save').disabled = true;
  $('remote-msg').hidden = false; say($('remote-msg'), 'Starting the tunnel…');
  try {
    const st = await invoke('set_route', { route, cloudflareToken });
    $('cf-token').value = '';
    editingRoute = false;
    say($('remote-msg'), 'Saved. Check it from outside once the tunnel is connected.', 'ok');
    showRemote(st.remote || null, true);
  } catch (e) { say($('remote-msg'), `Not saved: ${e}`, 'bad'); }
  remoteBusy = false; $('remote-save').disabled = false;
});
$('remote-check').addEventListener('click', async (ev) => {
  ev.target.disabled = true; const m = $('remote-check-msg'); m.hidden = false; say(m, 'Checking from outside…');
  try {
    const c = await invoke('check_route');
    say(m, c.detail, c.reachable && c.subscribers_need_token ? 'ok' : 'bad');
  } catch (e) { say(m, `Check failed: ${e}`, 'bad'); }
  ev.target.disabled = false;
});
$('remote-change').addEventListener('click', () => { editingRoute = true; $('remote-msg').hidden = true; refreshHosting(); });
$('remote-cancel').addEventListener('click', () => { editingRoute = false; $('remote-msg').hidden = true; refreshHosting(); });
$('remote-clear').addEventListener('click', async (ev) => {
  ev.target.disabled = true;
  try {
    const st = await invoke('clear_route');
    $('remote-msg').hidden = false; say($('remote-msg'), 'Stopped. Set the phone’s ntfy back to a server it can reach.');
    showRemote(st.remote || null, true);
  } catch (e) { $('remote-msg').hidden = false; say($('remote-msg'), `Not stopped: ${e}`, 'bad'); }
  ev.target.disabled = false;
});
function hidePassword() { $('phone-password').textContent = '••••••'; $('phone-password-show').textContent = 'Show'; }
$('phone-password-show').addEventListener('click', async (ev) => {
  if (ev.target.textContent === 'Hide') { hidePassword(); return; }
  try {
    const l = await invoke('phone_login');
    if (l) { $('phone-password').textContent = l.password; ev.target.textContent = 'Hide'; }
  } catch (e) { /* the status refresh explains a stopped supervisor */ }
});

let shownLink = null;
let phoneLinkBusy = false;
async function refreshPhoneLink() {
  if (phoneLinkBusy) return;
  phoneLinkBusy = true;
  let l;
  try { l = await invoke('get_phone_link'); }
  catch (e) { l = null; say($('link-msg'), `Could not show the linking code: ${e}`, 'bad'); }
  finally { phoneLinkBusy = false; }
  $('link-box').hidden = !l;
  $('link-msg').hidden = !!l;
  if (!l || l.link === shownLink) return;
  shownLink = l.link;
  const svg = $('link-qr'), q = 4; // quiet zone, in modules
  svg.setAttribute('viewBox', `${-q} ${-q} ${l.size + 2 * q} ${l.size + 2 * q}`);
  svg.replaceChildren();
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', l.path);
  path.setAttribute('fill', '#000');
  svg.append(path);
  $('link-text').textContent = l.link;
}
let importingEnrollment = false;
$('enroll-consent').addEventListener('change', (ev) => { $('enroll-import').disabled = importingEnrollment || !ev.target.checked; });
$('enroll-import').addEventListener('click', async (ev) => {
  importingEnrollment = true; ev.target.disabled = true;
  $('enroll-msg').hidden = false; say($('enroll-msg'), 'Choose the enrollment file…');
  try {
    const r = await invoke('import_enrollment');
    const left = r.cleanup_warning ? ` Note: ${r.cleanup_warning}.` : '';
    $('enroll-msg').hidden = r.outcome === 'cancelled';
    if (r.outcome === 'imported') say($('enroll-msg'), `Imported. Starting the sender…${left}`, 'ok');
    else if (r.outcome === 'failed') say($('enroll-msg'), `Import failed: ${r.error}${left}`, 'bad');
  } catch (e) { say($('enroll-msg'), `Import failed: ${e}`, 'bad'); }
  importingEnrollment = false; ev.target.disabled = !$('enroll-consent').checked; refreshHosting();
});
$('bg-ask').addEventListener('click', async (ev) => {
  ev.target.disabled = true; say($('bg-text'), 'Asking the desktop...');
  try { await invoke('request_background'); } catch (e) { /* shown by refreshBackground */ }
  ev.target.disabled = false; refreshBackground();
});

function tick() { refreshHosting(); refreshKup(); refreshBackground(); refreshPhoneLink(); }
tick();
setInterval(tick, 2000);
