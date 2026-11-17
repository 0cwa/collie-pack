'use strict';
const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const say = (el, text, cls) => { el.textContent = text; el.className = cls || ''; };

function sidecarText(s, what) {
  if (!s) return ['not available', 'bad'];
  if (s.state === 'not-enrolled') return ['waiting for an enrollment file', ''];
  if (s.state === 'running') {
    const extra = s.restarts ? ` (restarted ${s.restarts} time${s.restarts === 1 ? '' : 's'})` : '';
    return [`running, pid ${s.pid}${s.responding ? '' : ', not answering yet'}${extra}`, s.responding ? 'ok' : ''];
  }
  if (s.state === 'restarting') return [`stopped (${s.last_exit || 'exited'}), starting again`, 'bad'];
  return ['stopped', ''];
}

async function refreshHosting() {
  const startStop = $('start-stop');
  try {
    const st = await invoke('supervisor_status');
    const [w, wc] = sidecarText(st.whistle);
    say($('whistle'), `${st.whistle_url}: ${w}`, wc);
    const [c, cc] = sidecarText(st.colliesocket);
    say($('colliesocket'), c, cc);
    startStop.textContent = 'Stop hosting';
    startStop.dataset.action = 'stop';
  } catch (e) {
    say($('whistle'), 'not running', 'bad');
    say($('colliesocket'), 'not running', '');
    startStop.textContent = 'Start hosting';
    startStop.dataset.action = 'start';
  }
  startStop.hidden = false;
}

let pendingKup = null;
function showKup(k) {
  const text = $('kup-text'), set = $('kup-set'), confirm = $('kup-confirm');
  confirm.hidden = true; set.disabled = false; pendingKup = null;
  switch (k.state) {
    case 'ours': say(text, 'KUnifiedPush is set to deliver through Collie Whistle on this computer.', 'ok'); set.disabled = true; break;
    case 'unset': say(text, 'KUnifiedPush has no push provider yet.'); break;
    case 'other': {
      const u = k.config && k.config.Url;
      const kde = u && u.startsWith('https://unifiedpush.kde.org') ? " (KDE's default server)" : '';
      say(text, `KUnifiedPush uses another provider: ${k.provider}${u ? ` at ${u}` : ''}${kde}.`);
      if (k.needs_confirmation) {
        pendingKup = { kind: 'other', provider: k.provider, config: k.config };
        confirm.hidden = false;
      }
      break;
    }
    case 'not_running':
      say(text, 'KUnifiedPush is not running. Start it in System Settings, Push notifications (this app cannot start it). This page updates when it appears.', 'bad');
      set.disabled = true; break;
    default: say(text, k.message || 'Could not talk to KUnifiedPush.', 'bad');
  }
}

async function refreshKup() {
  if (!$('kup-confirm').hidden) return; // do not change the question under the user
  try { showKup(await invoke('kup_status')); } catch (e) { showKup({ state: 'error', message: String(e) }); }
}

async function applyKup(confirmation = null) {
  $('kup-set').disabled = true;
  try { showKup(await invoke('kup_apply', { confirmation })); } catch (e) { showKup({ state: 'error', message: String(e) }); }
}

async function refreshBackground() {
  const b = await invoke('background_status');
  let t;
  if (b.error) t = `Could not ask the desktop: ${b.error}`;
  else if (b.result && b.result.autostart) t = 'Hosting starts when you log in.';
  else if (b.result) t = 'The desktop did not allow starting at login.';
  else if (b.asked) t = 'Asked on first run. The answer was not kept; ask again to check.';
  else t = 'Asking the desktop...';
  say($('bg-text'), t, b.result && b.result.autostart ? 'ok' : '');
}

$('kup-set').addEventListener('click', () => applyKup());
$('kup-replace').addEventListener('click', () => applyKup(pendingKup));
$('kup-keep').addEventListener('click', () => { pendingKup = null; $('kup-confirm').hidden = true; refreshKup(); });
$('start-stop').addEventListener('click', async (ev) => {
  ev.target.disabled = true;
  try { await invoke(ev.target.dataset.action === 'stop' ? 'stop_hosting' : 'start_hosting'); } catch (e) { say($('whistle'), String(e), 'bad'); }
  ev.target.disabled = false; refreshHosting();
});
let importingEnrollment = false;
$('enroll-consent').addEventListener('change', (ev) => { $('enroll-import').disabled = importingEnrollment || !ev.target.checked; });
$('enroll-import').addEventListener('click', async (ev) => {
  importingEnrollment = true; ev.target.disabled = true; say($('enroll-msg'), 'Choose the file in the dialog...');
  try {
    const r = await invoke('import_enrollment');
    say($('enroll-msg'), r === null ? 'Nothing chosen.' : 'Imported. CollieSocket is starting. The copy of the file was deleted.', r === null ? '' : 'ok');
  } catch (e) { say($('enroll-msg'), `Not imported: ${e}`, 'bad'); }
  importingEnrollment = false; ev.target.disabled = !$('enroll-consent').checked; refreshHosting();
});
$('bg-ask').addEventListener('click', async (ev) => {
  ev.target.disabled = true; say($('bg-text'), 'Asking the desktop...');
  try { await invoke('request_background'); } catch (e) { /* shown by refreshBackground */ }
  ev.target.disabled = false; refreshBackground();
});

function tick() { refreshHosting(); refreshKup(); refreshBackground(); }
tick();
setInterval(tick, 2000);
