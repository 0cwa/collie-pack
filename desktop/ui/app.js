'use strict';

const desktopTransport = !!window.__TAURI__;
const kdeDesktop = desktopTransport && !/Mac|Win/i.test(navigator.platform);
if (!kdeDesktop) {
  for (const node of document.querySelectorAll('[data-kde]')) node.hidden = true;
}
let webToken = null;
let webAuthRejected = false;
let webAuthEpoch = 0;
let webAuthVerifying = false;
let webAuthAttemptId = 0;
let hostingState = 'loading'; // 'loading' | 'auth_required' | 'auth_rejected' | 'unreachable' | 'stopped' | 'running'
const webSignIn = document.getElementById('web-sign-in');
const $ = (id) => document.getElementById(id);
let passwordVisible = false;
let passwordRequest = 0;
const say = (el, value, cls = '') => {
  if (el.textContent !== value) el.textContent = value;
  if (el.className !== cls) el.className = cls;
};
const feedback = (id, value, cls = '') => {
  say($(id), value, cls);
  $(id).hidden = !value;
};

if (!desktopTransport) {
  document.body.classList.add('headless');
  for (const node of document.querySelectorAll('[data-capability="desktop"]')) node.hidden = true;
  for (const node of document.querySelectorAll('[data-capability="headless"]')) node.hidden = false;
  setWebToken(sessionStorage.getItem('collie-pack-token'));
}
function setWebToken(token) {
  token = token || null;
  if (token !== webToken) {
    webAuthEpoch++;
    if (passwordVisible) hidePassword();
  }
  webToken = token;
  webSignIn.hidden = desktopTransport || !!token;
  if (token) sessionStorage.setItem('collie-pack-token', token);
  else sessionStorage.removeItem('collie-pack-token');
}
function openWebAuth(error = '') {
  if (desktopTransport) return;
  $('web-auth').hidden = false;
  webSignIn.setAttribute('aria-expanded', 'true');
  $('web-token-input').value = '';
  $('web-auth-submit').disabled = false;
  feedback('web-auth-error', error, error ? 'bad' : '');
  if (error) $('web-token-input').setAttribute('aria-invalid', 'true');
  else $('web-token-input').removeAttribute('aria-invalid');
  $('web-token-input').focus();
}
function closeWebAuth({ restoreFocus = false, abortPending = false } = {}) {
  if (abortPending && webAuthVerifying) {
    webAuthVerifying = false;
    webAuthAttemptId++;
    webAuthEpoch++;
    setWebToken(null);
    hostingState = webAuthRejected ? 'auth_rejected' : 'auth_required';
    showHosting(null);
  }
  $('web-auth').hidden = true;
  webSignIn.setAttribute('aria-expanded', 'false');
  $('web-token-input').value = '';
  $('web-token-input').removeAttribute('aria-invalid');
  feedback('web-auth-error', '');
  $('web-auth-submit').disabled = false;
  if (restoreFocus) (webSignIn.hidden ? $(view + '-title') : webSignIn).focus();
}
if (!desktopTransport) {
  webSignIn.addEventListener('click', () => openWebAuth(webAuthRejected
    ? 'That session token was rejected. Copy the current token from collie-pack-headless web and try again.' : ''));
  $('web-auth-cancel').addEventListener('click', () => closeWebAuth({ restoreFocus: true, abortPending: true }));
  $('web-auth').addEventListener('keydown', (event) => {
    if (event.key === 'Escape') { event.preventDefault(); closeWebAuth({ restoreFocus: true, abortPending: true }); }
  });
  $('web-token-input').addEventListener('input', () => {
    $('web-token-input').removeAttribute('aria-invalid');
    if (!webAuthVerifying) feedback('web-auth-error', '');
  });
  $('web-auth-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    if (webAuthVerifying) return;
    const token = $('web-token-input').value.trim();
    if (!token) {
      $('web-token-input').setAttribute('aria-invalid', 'true');
      feedback('web-auth-error', 'Paste the session token printed by collie-pack-headless web.', 'bad');
      $('web-token-input').focus();
      return;
    }
    webAuthVerifying = true;
    webAuthRejected = false;
    $('web-auth-submit').disabled = true;
    $('web-token-input').removeAttribute('aria-invalid');
    feedback('web-auth-error', 'Checking session token…');
    webAuthEpoch++;
    const attemptEpoch = webAuthEpoch;
    const attemptId = ++webAuthAttemptId;
    webToken = token;
    sessionStorage.removeItem('collie-pack-token');
    webSignIn.hidden = true;
    hostingState = 'loading';
    feedback('services-message', '');
    showHosting(null);
    let result = await refreshHosting({ force: true, expectedEpoch: attemptEpoch });
    if (attemptId !== webAuthAttemptId) return;
    if (result === 'stale' && attemptEpoch === webAuthEpoch) {
      result = await refreshHosting({ force: true, expectedEpoch: attemptEpoch });
      if (attemptId !== webAuthAttemptId) return;
    }
    // A 401 bumps webAuthEpoch, so the check above comes back 'stale'. The token is gone now,
    // so refreshing again renders the rejection without sending a request.
    if (webAuthRejected) result = await refreshHosting({ force: true });
    webAuthVerifying = false;
    $('web-auth-submit').disabled = false;
    if (result === 'ok') {
      sessionStorage.setItem('collie-pack-token', token);
      closeWebAuth();
      $(view + '-title').focus();
    } else if (result === 'auth_rejected') {
      openWebAuth('That session token was rejected. Copy the current token from collie-pack-headless web and try again.');
    } else if (result === 'unreachable') {
      setWebToken(null);
      $('web-token-input').value = '';
      feedback('web-auth-error', 'Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.', 'bad');
      $('web-auth-submit').focus();
    }
  });
}
async function invoke(command, args) {
  if (desktopTransport) return window.__TAURI__.core.invoke(command, args);
  if (!webToken) {
    const err = new Error('Sign in with your web session token first.');
    err.code = 'auth_required';
    throw err;
  }
  const token = webToken;
  const epoch = webAuthEpoch;
  let response;
  try {
    response = await fetch(`/api/${encodeURIComponent(command)}`, {
      method: 'POST',
      headers: { 'Authorization': `Bearer ${token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(args || {}),
      cache: 'no-store'
    });
  } catch {
    if (epoch !== webAuthEpoch) { const err = new Error('Authentication attempt was replaced.'); err.code = 'stale_auth'; throw err; }
    const err = new Error('Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.');
    err.code = 'unreachable';
    throw err;
  }
  if (response.status === 401) {
    if (epoch === webAuthEpoch && webToken === token) {
      webAuthRejected = true;
      webAuthEpoch++;
      webToken = null;
      if (passwordVisible) hidePassword();
      sessionStorage.removeItem('collie-pack-token');
      webSignIn.hidden = false;
      if (!webAuthVerifying) openWebAuth('That session token was rejected. Copy the current token from collie-pack-headless web and try again.');
      const err = new Error('That session token was rejected. Copy the current token from collie-pack-headless web and try again.');
      err.code = 'auth_rejected';
      throw err;
    }
    const err = new Error('Authentication attempt was replaced.'); err.code = 'stale_auth'; throw err;
  }
  if (epoch !== webAuthEpoch) { const err = new Error('Authentication attempt was replaced.'); err.code = 'stale_auth'; throw err; }
  if (!response.ok) {
    const result = await response.json().catch(() => null);
    throw new Error(result?.error || `Request failed (HTTP ${response.status}).`);
  }
  return response.json();
}
function errorDetail(error) {
  const text = typeof error === 'string' ? error : error?.message || String(error || '');
  return text.replace(/^Error:\s*/, '').trim();
}

let logsTrigger = null;
async function openLogs(trigger) {
  logsTrigger = trigger;
  const panel = $('logs-panel');
  panel.hidden = false;
  $('logs-title').focus();
  $('logs-path').textContent = 'Loading…';
  $('logs-files').replaceChildren();
  feedback('logs-copy-status', '');
  try {
    const info = await invoke('logs_info');
    $('logs-path').textContent = info.logs_dir;
    $('logs-context').textContent = info.source === 'supervisor'
      ? `Path confirmed by the running ${info.runtime_kind.replace('_', ' ')} supervisor.`
      : `Expected ${info.runtime_kind.replace('_', ' ')} location from this Pack client; the supervisor is stopped or unreachable.`;
    $('logs-empty').hidden = info.files.some(file => file.exists);
    for (const file of info.files) {
      const item = document.createElement('li');
      item.textContent = `${file.label}: ${file.file_name} — ${file.exists ? 'present' : 'not created yet'}`;
      $('logs-files').append(item);
    }
  } catch (error) {
    $('logs-path').textContent = 'Could not determine the Pack log location.';
    $('logs-context').textContent = errorDetail(error);
    $('logs-empty').hidden = true;
  }
}
for (const id of ['logs-open', 'remote-logs-open']) $(id).addEventListener('click', event => openLogs(event.currentTarget));
$('logs-close').addEventListener('click', () => { $('logs-panel').hidden = true; logsTrigger?.focus(); });
$('logs-copy').addEventListener('click', async () => {
  const path = $('logs-path').textContent;
  if (!path || path === 'Loading…' || path.startsWith('Could not')) return;
  let copied = false;
  try { await navigator.clipboard.writeText(path); copied = true; } catch {}
  if (!copied) {
    const input = document.createElement('textarea');
    input.value = path; input.setAttribute('readonly', ''); input.style.position = 'fixed'; input.style.opacity = '0';
    document.body.append(input); input.select();
    try { copied = document.execCommand('copy'); } catch {}
    input.remove();
  }
  feedback('logs-copy-status', copied ? 'Copied the Pack host path.' : 'Copy was unavailable. Select and copy the path shown above.', copied ? 'ok' : 'bad');
});
let activeConfirm = null;
function finishConfirm(accepted) {
  if (!activeConfirm) return;
  const { resolve, trigger } = activeConfirm;
  activeConfirm = null;
  $('confirm-dialog').close();
  resolve(accepted);
  if (accepted) $(view + '-title').focus();
  else if (trigger?.isConnected && !trigger.hidden && !trigger.disabled) trigger.focus();
  else $(view + '-title').focus();
}
function confirmAction({ title, paragraphs, confirmLabel, trigger, guard }) {
  if (activeConfirm) return Promise.resolve(false);
  $('confirm-title').textContent = title;
  const body = $('confirm-body');
  body.replaceChildren(...paragraphs.map((text) => { const p = document.createElement('p'); p.textContent = text; return p; }));
  $('confirm-ok').textContent = confirmLabel;
  return new Promise((resolve) => {
    activeConfirm = { resolve, trigger, guard };
    $('confirm-dialog').showModal();
    $('confirm-cancel').focus();
  });
}
$('confirm-cancel').addEventListener('click', () => finishConfirm(false));
$('confirm-ok').addEventListener('click', () => finishConfirm(true));
$('confirm-dialog').addEventListener('cancel', (event) => { event.preventDefault(); finishConfirm(false); });
$('confirm-dialog').addEventListener('click', (event) => { if (event.target === $('confirm-dialog')) finishConfirm(false); });

let recoveryKeyInfo = null;
let recoveryBusy = false;
const recoveryDrafts = new Map();
const recoveryResults = new Map();
const recoveryCancelNotes = new Map();
let activeKeygenPrompt = null;
let activeLockPrompt = null;
let activeEraseConfirm = null;

function recoveryDeliveryText(state) {
  return {
    queued: 'Queued locally in CollieSocket — not sent to the push provider yet.',
    accepted_by_provider: 'Accepted by push provider — not proof the device received or ran it',
    expired: 'Expired before the push provider accepted it.',
    provider_rejected: 'Rejected by the push provider (HTTP 401/403).',
    gone: 'Push address is gone (HTTP 404/410) — linked device route marked stale.',
    cancelled: 'Cancelled on CollieSocket relay. Cancellation is best-effort until the device commits.',
    failed: 'Delivery failed before provider acceptance.',
    unknown: 'Unknown command ID — no record in CollieSocket.'
  }[state] || 'Unknown command ID — no record in CollieSocket.';
}

function recoveryDeviceKey(device) {
  return `${device.account_id || ''}:${device.receiver_id || ''}`;
}

function formatExpiryPreview(ttlSeconds) {
  const expiresAt = Math.floor(Date.now() / 1000) + ttlSeconds;
  const utc = new Date(expiresAt * 1000).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
  return { expiresAt, utc };
}

function isValidUuidV4(value) {
  return typeof value === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
}

function decodeCanonicalBase64Url(value) {
  if (typeof value !== 'string' || !/^[A-Za-z0-9_-]+$/.test(value)) return null;
  const pad = (4 - (value.length % 4)) % 4;
  if (pad === 3) return null;
  const b64 = value.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat(pad);
  let raw;
  try {
    raw = atob(b64);
  } catch {
    return null;
  }
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  const reencoded = btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  if (reencoded !== value) return null;
  return bytes;
}

function recoveryPublicKeyFingerprint(publicKeyB64) {
  const bytes = decodeCanonicalBase64Url(publicKeyB64);
  if (!bytes || bytes.length !== 32) return null;
  const parts = [];
  for (let i = 0; i < 12; i += 2) {
    parts.push(
      bytes[i].toString(16).toUpperCase().padStart(2, '0') +
      bytes[i + 1].toString(16).toUpperCase().padStart(2, '0')
    );
  }
  return parts.join('-');
}

function showRecoveryReachability(state) {
  if (!desktopTransport) return;
  const badge = $('recovery-reachability-badge');
  const summary = $('recovery-reachability-summary');
  if (!badge || !summary) return;
  if (state === 'armed') {
    badge.textContent = 'Armed';
    badge.className = 'badge';
    summary.textContent = 'Recovery check/ack listener is reachable and backed by a recorded phone-authenticated check on an enrolled receipt.';
  } else if (state === 'unreachable') {
    badge.textContent = 'Unreachable';
    badge.className = 'badge warn';
    summary.textContent = 'Recovery endpoint is configured, but no phone-authenticated check has succeeded or the local recovery listener is unreachable.';
  } else if (state === 'unsupported') {
    badge.textContent = 'Unsupported';
    badge.className = 'badge neutral';
    summary.textContent = 'Recovery check/ack reachability is unsupported until a recovery port and HTTPS public route are configured.';
  } else {
    badge.textContent = 'Unavailable';
    badge.className = 'badge neutral';
    summary.textContent = 'Recovery reachability status is not available yet.';
  }
}

async function refreshRecoveryReachability() {
  if (!desktopTransport) return;
  try {
    const state = await invoke('recovery_reachability', { recoveryOrigin: null });
    showRecoveryReachability(state);
  } catch (error) {
    const badge = $('recovery-reachability-badge');
    const summary = $('recovery-reachability-summary');
    if (badge) {
      badge.textContent = 'Error';
      badge.className = 'badge warn';
    }
    if (summary) summary.textContent = errorDetail(error) || 'Could not check recovery reachability.';
  }
}

let inspectedReceiptState = null;

function inspectRecoveryReceiptInput() {
  if (!desktopTransport) return null;
  const input = $('recovery-receipt-input');
  const preview = $('recovery-receipt-preview');
  const validation = $('recovery-enroll-validation');
  const confirmBox = $('recovery-receipt-confirm');
  const submit = $('recovery-enroll-submit');
  if (!input || !preview || !validation || !confirmBox || !submit) return null;

  const raw = input.value.trim();
  inspectedReceiptState = null;
  if (!raw) {
    preview.hidden = true;
    validation.hidden = true;
    validation.textContent = '';
    submit.disabled = true;
    return null;
  }

  const showValidation = (msg) => {
    validation.textContent = msg;
    validation.hidden = false;
    submit.disabled = true;
  };

  if (new TextEncoder().encode(raw).length > 4096) {
    preview.hidden = true;
    showValidation('Recovery receipt is too large.');
    return null;
  }

  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    preview.hidden = true;
    showValidation('Recovery receipt must be valid JSON.');
    return null;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    preview.hidden = true;
    showValidation('Recovery receipt must be a JSON object.');
    return null;
  }
  if (parsed.protocol !== 'remote-control/v1') {
    preview.hidden = true;
    showValidation('Unsupported recovery receipt protocol (expected remote-control/v1).');
    return null;
  }
  if (!Array.isArray(parsed.capabilities) || !parsed.capabilities.includes('remote-control/v1')) {
    preview.hidden = true;
    showValidation('Recovery receipt is missing the remote-control/v1 capability.');
    return null;
  }
  if (!isValidUuidV4(parsed.account_id) || !isValidUuidV4(parsed.receiver_id) || !isValidUuidV4(parsed.installation_id)) {
    preview.hidden = true;
    showValidation('Recovery receipt account_id, receiver_id, and installation_id must be valid lowercase UUIDv4 values.');
    return null;
  }
  if (typeof parsed.product !== 'string' || !/^[a-z0-9][a-z0-9._-]{0,63}$/.test(parsed.product)) {
    preview.hidden = true;
    showValidation('Recovery receipt has an invalid product identifier.');
    return null;
  }
  if (!Number.isInteger(parsed.enrollment_generation) || parsed.enrollment_generation < 1) {
    preview.hidden = true;
    showValidation('Recovery receipt enrollment_generation must be 1 or higher.');
    return null;
  }
  if (!['armed', 'unreachable', 'unsupported'].includes(parsed.reachability)) {
    preview.hidden = true;
    showValidation('Recovery receipt has an invalid reachability value.');
    return null;
  }
  if (typeof parsed.erase_allowed !== 'boolean' || typeof parsed.erase_after_unlink_consented !== 'boolean') {
    preview.hidden = true;
    showValidation('Recovery receipt permission flags must be booleans.');
    return null;
  }
  if (parsed.erase_after_unlink_consented && !parsed.erase_allowed) {
    preview.hidden = true;
    showValidation('Recovery receipt cannot consent to post-unlink erase when erase_allowed is false.');
    return null;
  }
  const ctrlPk = decodeCanonicalBase64Url(parsed.controller_public_key);
  if (!ctrlPk || ctrlPk.length !== 32) {
    preview.hidden = true;
    showValidation('Recovery receipt controller_public_key is malformed.');
    return null;
  }
  const deviceFingerprint = recoveryPublicKeyFingerprint(parsed.device_public_key);
  if (!deviceFingerprint) {
    preview.hidden = true;
    showValidation('Recovery receipt device_public_key is malformed.');
    return null;
  }
  const devSig = decodeCanonicalBase64Url(parsed.device_signature);
  if (!devSig || devSig.length !== 64) {
    preview.hidden = true;
    showValidation('Recovery receipt device_signature is malformed.');
    return null;
  }

  $('recovery-receipt-fingerprint').textContent = deviceFingerprint;
  $('recovery-receipt-label').textContent = (typeof parsed.label === 'string' && parsed.label.trim()) ? parsed.label.trim() : 'Unnamed linked device';
  $('recovery-receipt-product').textContent = parsed.product;
  $('recovery-receipt-install').textContent = parsed.installation_id;
  $('recovery-receipt-generation').textContent = String(parsed.enrollment_generation);
  $('recovery-receipt-permissions').textContent = parsed.erase_allowed
    ? (parsed.erase_after_unlink_consented
      ? 'Lock and erase (post-unlink erase consented)'
      : 'Lock and erase (only while linked)')
    : 'Lock only';
  $('recovery-receipt-reachability').textContent = parsed.reachability;
  preview.hidden = false;

  if (!recoveryKeyInfo) {
    showValidation('Create a local owner recovery key above before enrolling a recovery receipt.');
    return null;
  }
  if (parsed.controller_public_key !== recoveryKeyInfo.public_key) {
    showValidation('This receipt’s controller public key does not match this computer’s owner recovery key.');
    return null;
  }

  validation.hidden = true;
  validation.textContent = '';
  inspectedReceiptState = { raw, parsed, deviceFingerprint };
  submit.disabled = recoveryBusy || !confirmBox.checked;
  return inspectedReceiptState;
}

function showRecoveryKey(info) {
  recoveryKeyInfo = info || null;
  if (!desktopTransport) return;
  $('recovery-key-facts').hidden = !recoveryKeyInfo;
  if (recoveryKeyInfo) {
    say($('recovery-key-state'), 'Passphrase-encrypted owner recovery key is stored locally on this computer.');
    $('recovery-public-key').textContent = recoveryKeyInfo.public_key;
    $('recovery-fingerprint').textContent = recoveryKeyInfo.fingerprint;
    $('recovery-keygen').textContent = 'Rotate owner recovery key';
  } else {
    say($('recovery-key-state'), 'No owner recovery key created on this computer yet.');
    $('recovery-public-key').textContent = '';
    $('recovery-fingerprint').textContent = '';
    $('recovery-keygen').textContent = 'Create owner recovery key';
  }
  inspectRecoveryReceiptInput();
}

async function refreshRecoveryKey() {
  if (!desktopTransport) return;
  try {
    showRecoveryKey(await invoke('recovery_key_info'));
  } catch (error) {
    say($('recovery-key-state'), errorDetail(error) || 'Could not inspect local recovery key.', 'bad');
  }
}

function finishKeygenPrompt(confirmed) {
  if (!activeKeygenPrompt) return;
  const { resolve, trigger } = activeKeygenPrompt;
  const p1 = $('recovery-keygen-passphrase').value;
  const p2 = $('recovery-keygen-passphrase-confirm').value;
  if (confirmed && (!p1 || p1 !== p2)) return;
  activeKeygenPrompt = null;
  $('recovery-keygen-passphrase').value = '';
  $('recovery-keygen-passphrase-confirm').value = '';
  $('recovery-keygen-dialog-msg').hidden = true;
  $('recovery-keygen-dialog-msg').textContent = '';
  $('recovery-keygen-ok').disabled = true;
  $('recovery-keygen-dialog').close();
  resolve(confirmed ? p1 : null);
  if (confirmed) $(view + '-title').focus();
  else if (trigger?.isConnected && !trigger.hidden && !trigger.disabled) trigger.focus();
  else $(view + '-title').focus();
}

function promptRecoveryKeygen({ title, confirmLabel, paragraphs, trigger }) {
  if (activeKeygenPrompt || activeLockPrompt || activeEraseConfirm || activeConfirm) return Promise.resolve(null);
  $('recovery-keygen-title').textContent = title;
  $('recovery-keygen-ok').textContent = confirmLabel;
  const body = $('recovery-keygen-body');
  body.replaceChildren(...paragraphs.map((text) => { const p = document.createElement('p'); p.textContent = text; return p; }));
  $('recovery-keygen-passphrase').value = '';
  $('recovery-keygen-passphrase-confirm').value = '';
  $('recovery-keygen-dialog-msg').hidden = true;
  $('recovery-keygen-dialog-msg').textContent = '';
  $('recovery-keygen-ok').disabled = true;
  return new Promise((resolve) => {
    activeKeygenPrompt = { resolve, trigger };
    $('recovery-keygen-dialog').showModal();
    $('recovery-keygen-passphrase').focus();
  });
}

function syncKeygenPromptInputs() {
  if (!activeKeygenPrompt) return;
  const p1 = $('recovery-keygen-passphrase').value;
  const p2 = $('recovery-keygen-passphrase-confirm').value;
  const msg = $('recovery-keygen-dialog-msg');
  if (p1.length > 0 && p2.length > 0 && p1 !== p2) {
    msg.textContent = 'Passphrases do not match.';
    msg.hidden = false;
    $('recovery-keygen-ok').disabled = true;
  } else {
    msg.hidden = true;
    msg.textContent = '';
    $('recovery-keygen-ok').disabled = !(p1.length > 0 && p1 === p2);
  }
}

$('recovery-keygen-passphrase')?.addEventListener('input', syncKeygenPromptInputs);
$('recovery-keygen-passphrase-confirm')?.addEventListener('input', syncKeygenPromptInputs);
$('recovery-keygen-cancel')?.addEventListener('click', () => finishKeygenPrompt(false));
$('recovery-keygen-ok')?.addEventListener('click', () => finishKeygenPrompt(true));
$('recovery-keygen-dialog')?.addEventListener('cancel', (event) => { event.preventDefault(); finishKeygenPrompt(false); });
$('recovery-keygen-dialog')?.addEventListener('click', (event) => { if (event.target === $('recovery-keygen-dialog')) finishKeygenPrompt(false); });

function finishLockPrompt(confirmed) {
  if (!activeLockPrompt) return;
  const { resolve, trigger } = activeLockPrompt;
  const passphrase = $('recovery-lock-passphrase-input').value;
  if (confirmed && !passphrase) return;
  activeLockPrompt = null;
  $('recovery-lock-passphrase-input').value = '';
  $('recovery-lock-ok').disabled = true;
  $('recovery-lock-dialog').close();
  resolve(confirmed ? passphrase : null);
  if (confirmed) $(view + '-title').focus();
  else if (trigger?.isConnected && !trigger.hidden && !trigger.disabled) trigger.focus();
  else $(view + '-title').focus();
}

function confirmRecoveryLock({ title, paragraphs, trigger }) {
  if (activeKeygenPrompt || activeLockPrompt || activeEraseConfirm || activeConfirm) return Promise.resolve(null);
  $('recovery-lock-title').textContent = title;
  const body = $('recovery-lock-body');
  body.replaceChildren(...paragraphs.map((text) => { const p = document.createElement('p'); p.textContent = text; return p; }));
  $('recovery-lock-passphrase-input').value = '';
  $('recovery-lock-ok').disabled = true;
  return new Promise((resolve) => {
    activeLockPrompt = { resolve, trigger };
    $('recovery-lock-dialog').showModal();
    $('recovery-lock-passphrase-input').focus();
  });
}

$('recovery-lock-passphrase-input')?.addEventListener('input', ({ currentTarget }) => {
  if (!activeLockPrompt) return;
  $('recovery-lock-ok').disabled = currentTarget.value.length === 0;
});
$('recovery-lock-cancel')?.addEventListener('click', () => finishLockPrompt(false));
$('recovery-lock-ok')?.addEventListener('click', () => finishLockPrompt(true));
$('recovery-lock-dialog')?.addEventListener('cancel', (event) => { event.preventDefault(); finishLockPrompt(false); });
$('recovery-lock-dialog')?.addEventListener('click', (event) => { if (event.target === $('recovery-lock-dialog')) finishLockPrompt(false); });

if (desktopTransport) {
  $('recovery-keygen')?.addEventListener('click', async ({ currentTarget }) => {
    if (recoveryBusy) return;
    const isRotate = !!recoveryKeyInfo;
    const paragraphs = isRotate ? [
      'Creating a new owner recovery key replaces the encrypted private signing key stored on this computer.',
      'Any linked device still holding the old public key will reject new recovery commands until you pair the new public key on that device.',
      'Your passphrase encrypts the key on disk and is never saved or echoed.'
    ] : [
      'Choose a passphrase to encrypt your local owner recovery signing key on this computer.',
      'Your passphrase is never stored or echoed and must be entered each time you sign a lock or erase command.'
    ];
    const passphrase = await promptRecoveryKeygen({
      title: isRotate ? 'Rotate owner recovery key?' : 'Create owner recovery key',
      confirmLabel: isRotate ? 'Rotate key' : 'Create key',
      trigger: currentTarget,
      paragraphs
    });
    if (!passphrase) return;
    recoveryBusy = true;
    syncHostControls();
    feedback('recovery-key-msg', '');
    try {
      const info = await invoke('recovery_keygen', { passphrase, replace: isRotate });
      showRecoveryKey(info);
      feedback('recovery-key-msg', 'Passphrase-sealed owner recovery key saved locally on this computer.', 'ok');
    } catch (error) {
      feedback('recovery-key-msg', errorDetail(error) || 'Could not create owner recovery key.', 'bad');
    } finally {
      recoveryBusy = false;
      syncHostControls();
    }
  });
  $('recovery-copy-key')?.addEventListener('click', async () => {
    if (!recoveryKeyInfo?.public_key) return;
    try {
      await navigator.clipboard.writeText(recoveryKeyInfo.public_key);
      feedback('recovery-key-msg', 'Owner recovery public key copied.', 'ok');
    } catch {
      feedback('recovery-key-msg', 'Could not copy the public key. Select and copy it manually.', 'bad');
    }
  });
  $('recovery-reachability-refresh')?.addEventListener('click', () => {
    void refreshRecoveryReachability();
  });
  $('recovery-enroll-toggle')?.addEventListener('click', () => {
    const form = $('recovery-enroll-form');
    const toggle = $('recovery-enroll-toggle');
    if (!form || !toggle) return;
    const opening = form.hidden;
    form.hidden = !opening;
    toggle.setAttribute('aria-expanded', String(opening));
    if (opening) {
      feedback('recovery-enroll-msg', '');
      $('recovery-receipt-input')?.focus();
    }
  });
  $('recovery-enroll-cancel')?.addEventListener('click', () => {
    const form = $('recovery-enroll-form');
    const toggle = $('recovery-enroll-toggle');
    if (form) form.hidden = true;
    if (toggle) toggle.setAttribute('aria-expanded', 'false');
    if ($('recovery-receipt-input')) $('recovery-receipt-input').value = '';
    if ($('recovery-receipt-confirm')) $('recovery-receipt-confirm').checked = false;
    inspectRecoveryReceiptInput();
    toggle?.focus();
  });
  $('recovery-receipt-load')?.addEventListener('click', () => {
    $('recovery-receipt-file')?.click();
  });
  $('recovery-receipt-file')?.addEventListener('change', async ({ currentTarget }) => {
    const file = currentTarget.files?.[0];
    currentTarget.value = '';
    if (!file) return;
    feedback('recovery-enroll-msg', '');
    if (file.size > 4096) {
      if ($('recovery-receipt-preview')) $('recovery-receipt-preview').hidden = true;
      if ($('recovery-enroll-validation')) {
        $('recovery-enroll-validation').textContent = 'Selected receipt file is too large (max 4096 bytes).';
        $('recovery-enroll-validation').hidden = false;
      }
      if ($('recovery-enroll-submit')) $('recovery-enroll-submit').disabled = true;
      return;
    }
    try {
      const text = await file.text();
      if ($('recovery-receipt-input')) $('recovery-receipt-input').value = text;
      if ($('recovery-receipt-confirm')) $('recovery-receipt-confirm').checked = false;
      inspectRecoveryReceiptInput();
    } catch {
      feedback('recovery-enroll-msg', 'Could not read the selected receipt file.', 'bad');
    }
  });
  $('recovery-receipt-input')?.addEventListener('input', () => {
    if ($('recovery-receipt-confirm')) $('recovery-receipt-confirm').checked = false;
    feedback('recovery-enroll-msg', '');
    inspectRecoveryReceiptInput();
  });
  $('recovery-receipt-confirm')?.addEventListener('change', () => {
    inspectRecoveryReceiptInput();
  });
  $('recovery-enroll-submit')?.addEventListener('click', async () => {
    if (recoveryBusy) return;
    const inspected = inspectRecoveryReceiptInput();
    if (!inspected || !$('recovery-receipt-confirm')?.checked) return;
    recoveryBusy = true;
    syncHostControls();
    feedback('recovery-enroll-msg', '');
    try {
      const res = await invoke('recovery_enroll_receipt', { receiptJson: inspected.raw });
      const form = $('recovery-enroll-form');
      const toggle = $('recovery-enroll-toggle');
      if (form) form.hidden = true;
      if (toggle) toggle.setAttribute('aria-expanded', 'false');
      if ($('recovery-receipt-input')) $('recovery-receipt-input').value = '';
      if ($('recovery-receipt-confirm')) $('recovery-receipt-confirm').checked = false;
      inspectRecoveryReceiptInput();
      const fp = res?.device_fingerprint || inspected.deviceFingerprint;
      const relayNote = res?.relay_confirmed
        ? `Confirmed with CollieSocket (grant revision ${res.grant_revision ?? '1'}).`
        : 'Saved locally (CollieSocket relay configuration is not initialized yet).';
      feedback('recovery-enroll-msg', `Enrolled recovery receipt for device fingerprint ${fp}. ${relayNote}`, 'ok');
      void refreshRecoveryReachability();
      void refreshHosting();
    } catch (error) {
      feedback('recovery-enroll-msg', errorDetail(error) || 'Could not enroll recovery receipt.', 'bad');
    } finally {
      recoveryBusy = false;
      syncHostControls();
    }
  });
}

function finishEraseConfirm(confirmed) {
  if (!activeEraseConfirm) return;
  const { resolve, trigger, allowed } = activeEraseConfirm;
  const typed = $('recovery-erase-confirm-input').value;
  const passphrase = $('recovery-erase-passphrase-input').value;
  if (confirmed && (!typed || !allowed.includes(typed) || !passphrase)) return;
  activeEraseConfirm = null;
  $('recovery-erase-dialog').close();
  $('recovery-erase-confirm-input').value = '';
  $('recovery-erase-passphrase-input').value = '';
  $('recovery-erase-ok').disabled = true;
  resolve(confirmed ? { confirmation: typed, passphrase } : null);
  if (confirmed) $(view + '-title').focus();
  else if (trigger?.isConnected && !trigger.hidden && !trigger.disabled) trigger.focus();
  else $(view + '-title').focus();
}

function confirmRecoveryErase({ title, paragraphs, allowedConfirmations, expectedHint, trigger }) {
  if (activeKeygenPrompt || activeLockPrompt || activeEraseConfirm || activeConfirm) return Promise.resolve(null);
  const allowed = allowedConfirmations.filter(v => typeof v === 'string' && v.length > 0);
  if (!allowed.length) return Promise.resolve(null);
  $('recovery-erase-title').textContent = title;
  const body = $('recovery-erase-body');
  body.replaceChildren(...paragraphs.map((text) => { const p = document.createElement('p'); p.textContent = text; return p; }));
  $('recovery-erase-expected').textContent = expectedHint;
  $('recovery-erase-confirm-input').value = '';
  $('recovery-erase-passphrase-input').value = '';
  $('recovery-erase-ok').disabled = true;
  return new Promise((resolve) => {
    activeEraseConfirm = { resolve, trigger, allowed };
    $('recovery-erase-dialog').showModal();
    $('recovery-erase-confirm-input').focus();
  });
}

function syncEraseDialogInputs() {
  if (!activeEraseConfirm) return;
  const val = $('recovery-erase-confirm-input').value;
  const passphrase = $('recovery-erase-passphrase-input').value;
  $('recovery-erase-ok').disabled = !(val.length > 0 && activeEraseConfirm.allowed.includes(val) && passphrase.length > 0);
}

$('recovery-erase-confirm-input')?.addEventListener('input', syncEraseDialogInputs);
$('recovery-erase-passphrase-input')?.addEventListener('input', syncEraseDialogInputs);
$('recovery-erase-cancel')?.addEventListener('click', () => finishEraseConfirm(false));
$('recovery-erase-ok')?.addEventListener('click', () => finishEraseConfirm(true));
$('recovery-erase-dialog')?.addEventListener('cancel', (event) => { event.preventDefault(); finishEraseConfirm(false); });
$('recovery-erase-dialog')?.addEventListener('click', (event) => { if (event.target === $('recovery-erase-dialog')) finishEraseConfirm(false); });
const views = kdeDesktop ? ['hosting', 'remote', 'enroll', 'kup'] : ['hosting', 'remote', 'enroll'];
let view;
let setupStep = 'pushes';
let setupProviderChoice = null;
let setupPairingAccepted = false;
function mountSetupWorkspaces(step) {
  $('remote').append($('remote-workspace'));
  $('pair-page').append($('pairing-workspace'));
  if (step === 'pushes') $('setup-remote-slot').append($('remote-workspace'));
  if (step === 'pair') $('setup-pairing-slot').append($('pairing-workspace'));
}
function setupHash(step = setupStep) { return `#setup/${step}`; }
function setupGo(step) { location.hash = setupHash(step); }
function renderSetup() {
  const steps = ['pushes', 'ntfy', 'pair', 'test'];
  const index = steps.indexOf(setupStep);
  const paired = hosting?.enrolled === true || (hosting?.devices_verified === true && (hosting.devices || []).some(d => d.active === true));
  const managed = hosting?.remote;
  const managedReady = !!managed && managed.active !== false && managed.provider?.responding === true;
  const externalAllowed = !managed || managed.endpoint_policy === 'allow_external';
  const managedSelected = setupProviderChoice === 'managed' || (setupProviderChoice === null && managedReady);
  const canUseExternal = setupProviderChoice === 'external' && externalAllowed;
  const externalUrl = $('setup-external-url').value.trim();
  let validExternalUrl = externalUrl === '';
  if (!validExternalUrl) {
    try { const url = new URL(externalUrl); validExternalUrl = url.protocol === 'https:' && !!url.hostname; } catch {}
  }
  const needsRecovery = hostingState !== 'running' || hostingStatusUncertain || !hosting?.devices_verified;
  let recovery = '';
  if (hostingState === 'loading') recovery = 'Checking Pack status…';
  else if (hostingState === 'auth_required' || hostingState === 'auth_rejected') recovery = 'Sign in with the current web session token to check Pack status and continue phone setup.';
  else if (hostingState === 'unreachable') recovery = 'Pack could not verify its current status. Check that the headless web server is running, then retry.';
  else if (hostingState !== 'running') recovery = 'Start background services in Overview before continuing phone setup.';
  else if (hostingStatusUncertain) recovery = 'The latest status could not be verified. Refresh Pack status before continuing.';
  else if (!hosting?.devices_verified) recovery = 'Pack couldn’t check which devices are paired. Open Accounts & devices to review them.';
  else if (setupStep === 'pushes' && managed && !managedReady) recovery = 'The saved Pack push server is not ready. Recover it in Collie Whistle & public access before continuing.';
  else if (setupStep === 'ntfy' && managedSelected && managed && managed.active === false) recovery = 'The saved Pack push server is unavailable. Recover it in Collie Whistle & public access before configuring ntfy.';
  else if (setupStep === 'ntfy' && managedSelected && !managedReady) recovery = 'Choose a ready Pack push server or choose an allowed external HTTPS server in step 1.';
  else if (setupStep === 'ntfy' && !managedSelected && !canUseExternal) recovery = 'Choose an allowed push server in step 1 before configuring ntfy.';
  else if (setupStep === 'pair' && managedSelected && !managedReady) recovery = 'Choose and configure a ready Pack push server before pairing.';
  else if (setupStep === 'pair' && !managedSelected && !canUseExternal) recovery = 'Choose and configure an allowed push server in step 1 before pairing.';
  else if (setupStep === 'pair' && canUseExternal && !validExternalUrl) recovery = 'Fix or clear the optional external HTTPS server URL in step 2 before pairing.';
  else if (setupStep === 'pair' && paired && !setupPairingAccepted) recovery = 'Pack already sees an authorized device. Open Accounts & devices to add another account or a linked device.';
  else if (setupStep === 'test' && !paired) recovery = 'Pair Collie IM and wait for Pack to verify the authorized device before testing delivery.';
  say($('setup-recovery-text'), recovery);
  $('setup-recovery').hidden = !recovery;
  $('setup-retry').hidden = !['unreachable', 'loading'].includes(hostingState) && !hostingStatusUncertain;
  $('setup-sign-in').hidden = !['auth_required', 'auth_rejected'].includes(hostingState);
  $('setup-overview').hidden = hostingState !== 'stopped';
  const blocked = needsRecovery || !!recovery;
  for (const step of steps) $('setup-panel-' + step).hidden = blocked || step !== setupStep;
  $('setup-live-status').hidden = !hosting || !hosting.devices_verified;
  if (hosting?.devices_verified) say($('setup-live-status'), paired
    ? 'Pack has verified at least one authorized device. Phone delivery remains untested.'
    : 'Pack has verified that no phone is paired yet.');
  for (const item of document.querySelectorAll('#setup-steps [data-step]')) {
    if (item.dataset.step === setupStep) item.setAttribute('aria-current', 'step'); else item.removeAttribute('aria-current');
  }
  $('setup-back').hidden = index <= 0;
  $('setup-next').hidden = blocked || setupStep === 'test';
  $('setup-next').textContent = setupStep === 'pushes' ? 'Continue to distributor' : setupStep === 'ntfy' ? 'Continue to pairing' : 'Continue to test';
  $('setup-next').disabled = setupStep === 'pushes'
    ? !(managedSelected && managedReady || canUseExternal)
    : setupStep === 'ntfy' ? !(managedSelected && managedReady || canUseExternal && validExternalUrl) : !paired;
  $('setup-exit').hidden = false;
  $('setup-managed-option').hidden = false;
  $('setup-external-option').hidden = !externalAllowed;
  $('setup-provider-managed').checked = managedSelected;
  $('setup-provider-external').checked = canUseExternal;
  $('setup-remote-slot').hidden = !managedSelected;
  $('setup-policy-warning').hidden = externalAllowed || !managed;
  $('setup-ntfy-managed').hidden = !managedReady || canUseExternal;
  $('setup-ntfy-external').hidden = !canUseExternal;
  if (managedReady) $('setup-ntfy-url').textContent = managed.public_url;
  $('setup-pair-external-url').hidden = !canUseExternal || !externalUrl;
  $('setup-pair-external-url-value').textContent = canUseExternal ? externalUrl : '';
  $('setup-observed-state').textContent = !hosting ? 'Pack has no current status to report.'
    : !hosting.devices_verified ? 'Pack could not verify authorized devices.'
    : paired ? 'Pack reports an authorized device. This does not confirm that a notification reached the phone.'
    : 'Pack reports no authorized device yet. Pair Collie IM before testing delivery.';
  $('setup-password-show').textContent = passwordVisible ? 'Hide' : 'Show';
  $('setup-password-show').setAttribute('aria-label', passwordVisible ? 'Hide subscriber password' : 'Show subscriber password');
  $('phone-password-show').hidden = view === 'setup' && setupStep !== 'ntfy';
}
function showView(focus) {
  const previousView = view;
  const previousStep = setupStep;
  const requested = location.hash.slice(1);
  const match = /^setup\/(pushes|ntfy|pair|test)$/.exec(requested);
  const addAccount = requested === 'enroll/add';
  selectedAccount = accountRoutes.get(requested) || null;
  const pairingPage = addAccount || !!selectedAccount;
  if (pairingPage && !pairingSession && !pairingBusy) {
    feedback('pair-msg', '');
    feedback('pair-result', '');
    pairingAccount = selectedAccount;
  }
  $('account-home').hidden = pairingPage;
  $('pair-page').hidden = !pairingPage;
  $('enroll-title').textContent = selectedAccount ? 'Add linked device' : addAccount ? 'Add account' : 'Accounts & devices';
  view = pairingPage ? 'enroll' : match ? 'setup' : views.includes(requested) ? requested : 'hosting';
  if (match) setupStep = match[1];
  mountSetupWorkspaces(view === 'setup' ? setupStep : null);
  $('phone-password-show').hidden = view === 'setup' && setupStep !== 'ntfy';
  for (const id of views) $(id).hidden = id !== view;
  $('setup').hidden = view !== 'setup';
  for (const link of document.querySelectorAll('nav a')) {
    if (link.hash === '#' + view) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (passwordVisible && (previousView !== view || previousStep !== setupStep)) hidePassword();
  else if (view !== 'remote' && !(view === 'setup' && setupStep === 'ntfy')) hidePassword();
  if (view !== 'hosting') clearBarkupOffer();
  if (view === 'setup') renderSetup();
  updatePairingControls();
  if (focus) {
    if (view === 'setup' && !$('setup-recovery').hidden) $('setup-recovery').focus();
    else $(view === 'setup' ? `setup-${setupStep}-title` : view + '-title').focus();
  }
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

function sidecarText(s, { paused = false } = {}) {
  if (paused) return ['Paused', ''];
  if (!s || s.state === 'stopped') return ['Stopped', ''];
  if (s.state === 'not-enrolled') return ['Waiting for a paired device', ''];
  if (s.state === 'running') return s.responding ? ['Running', 'ok'] : ['Starting…', ''];
  if (s.last_exit && s.last_exit !== 'stopped') return [`Restarting after an error (${s.last_exit})`, 'bad'];
  return ['Starting…', ''];
}

const encryptedPush = 'Encrypted CollieSocket';
const legacyPush = 'Legacy MollySocket (unencrypted)';
const unknownPush = 'Protection unverified';

function modeText(device) {
  if (device.mode === 'legacy_unkeyed' || device.mode === 'molly_primary') return legacyPush;
  return /^encrypted_v[1-4]$/.test(device.mode) ? encryptedPush : unknownPush;
}

function modeBadgeClass(label) {
  if (label === encryptedPush) return 'badge';
  if (label === legacyPush) return 'badge warn';
  return 'badge neutral';
}

// Keep Signal account identifiers out of browser history.
const accountRoutes = new Map();
let selectedAccount = null;
let pairingAccount = null;
function eligibleAccounts(status) {
  const bridges = new Map();
  if (status?.devices_verified) for (const d of status.devices || []) {
    if (d.active !== true || !d.account_id || !(d.device_id >= 2 && d.device_id <= 2147483647)
      || (d.mode !== 'molly_primary' && !/^encrypted_v[1-4]$/.test(d.mode))) continue;
    if (!bridges.has(d.account_id)) bridges.set(d.account_id, d.device_id);
    else if (bridges.get(d.account_id) !== d.device_id) bridges.set(d.account_id, null);
  }
  return bridges;
}

function deviceLabel(device) {
  const name = device.label?.trim();
  return name && name !== hosting?.pairing_host_label && !/^default$/i.test(name) ? name : '';
}

function deviceBaseTitle(device) {
  if (device.mode === 'molly_primary') return 'Molly primary';
  return deviceLabel(device) || (device.is_primary === true ? 'Primary phone'
    : device.is_primary === false ? 'Linked device' : 'Device');
}

function deviceStateText(device) {
  return {
    revoked: 'Revoked',
    stale: 'Stale',
    provider_rejected: 'Rejected by push server'
  }[device.state] || (device.active === true ? 'Active' : device.active === false ? 'Inactive' : 'Status unverified');
}

function unavailableSummary() {
  if (hostingState === 'loading') return ['Checking…', ''];
  if (hostingState === 'auth_required') return ['Sign in to view status', ''];
  if (hostingState === 'auth_rejected') return ['Session token rejected', 'bad'];
  if (hostingState === 'unreachable') return ['Web server unreachable', 'bad'];
  return ['Stopped (background services are off)', ''];
}

let lastDevices;
function accountLabels(devices) {
  const accounts = [...new Set(devices.map(device => device.account_id).filter(Boolean))];
  const base = new Map(accounts.map(id => {
    const rows = devices.filter(device => device.account_id === id);
    const primary = rows.find(d => d.is_primary === true) || rows.find(d => d.is_primary == null);
    const label = primary && deviceLabel(primary);
    return [id, label && label !== 'Primary phone' ? label : 'Signal account'];
  }));
  const counts = new Map();
  for (const label of base.values()) counts.set(label, (counts.get(label) || 0) + 1);
  const labels = new Map();
  const used = new Set();
  for (const id of accounts) {
    const name = base.get(id);
    let label = name;
    if (counts.get(name) > 1) {
      let length = Math.min(8, id.length);
      label = `${name} (ID ending in ${id.slice(-length)})`;
      while (used.has(label) && length < id.length) {
        length = Math.min(id.length, length + 4);
        label = `${name} (ID ending in ${id.slice(-length)})`;
      }
      if (used.has(label)) {
        let number = accounts.indexOf(id) + 1;
        label = `${name} (account ${number})`;
        while (used.has(label)) label = `${name} (account ${++number})`;
      }
    }
    if (used.has(label)) {
      let number = accounts.indexOf(id) + 1;
      label = `${name} (account ${number})`;
      while (used.has(label)) label = `${name} (account ${++number})`;
    }
    labels.set(id, label);
    used.add(label);
  }
  return labels;
}
function showDevices(st) {
  const devices = st?.devices || [];
  const list = $('devices-list');
  const empty = $('devices-empty');
  empty.hidden = devices.length > 0;
  const emptyText = hostingState === 'loading' ? 'Checking authorized devices…'
    : hostingState === 'auth_required' ? 'Sign in with your web session token to view authorized devices.'
    : hostingState === 'auth_rejected' ? 'Your session token was rejected. Sign in again to view authorized devices.'
    : hostingState === 'unreachable' ? 'Could not reach the Collie Pack web server to load authorized devices.'
    : !st ? 'Start background services in Overview to view authorized devices.'
    : st.devices_verified ? 'No devices paired yet.'
    : 'Pack could not verify authorized devices from CollieSocket yet.';
  say(empty, emptyText, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'bad' : '');
  list.hidden = devices.length === 0;
  const active = devices.filter(d => d.active === true && (d.mode !== 'molly_primary' || st?.molly_origin));
  const modes = new Set(active.map(modeText));
  const encrypted = modes.has(encryptedPush);
  const legacy = modes.has(legacyPush);
  const incomplete = modes.has(unknownPush) || devices.some(d => d.active == null)
    || (st?.devices_verified === false && (st.enrolled || devices.length > 0));
  const known = encrypted && legacy ? 'Mixed encrypted and legacy push'
    : encrypted ? encryptedPush : legacy ? legacyPush : '';
  const relayModeLabel = incomplete ? (known ? `${known} · Some devices unverified` : unknownPush) : known;
  const relayBadgeClass = !relayModeLabel ? 'badge'
    : (legacy ? 'badge warn' : incomplete ? 'badge neutral' : 'badge');
  feedback('relay-mode', relayModeLabel, relayBadgeClass);
  $('legacy-push-note').hidden = !legacy || (desktopTransport && devices.some(d => d.mode === 'molly_primary'));
  const key = JSON.stringify([devices, st?.molly_origin, st?.devices_verified, st?.pairing_host_label]);
  if (key === lastDevices) return;
  lastDevices = key;
  const endpoints = $('relay-endpoints');
  const origins = [...new Set(active.map(d => d.endpoint_origin || 'Push server unverified'))];
  endpoints.replaceChildren();
  endpoints.hidden = origins.length === 0;
  $('relay-endpoints-label').hidden = origins.length === 0;
  for (const origin of origins) {
    const item = document.createElement('li');
    item.textContent = origin;
    endpoints.append(item);
  }
  list.replaceChildren();
  const accountNames = accountLabels(devices);
  const groups = new Map();
  const bridges = eligibleAccounts(st);
  for (const device of devices) {
    const id = device.account_id;
    if (groups.has(id)) continue;
    const card = document.createElement('article');
    card.className = 'service account-card';
    const header = document.createElement('div');
    header.className = 'account-header row';
    const name = document.createElement('h3');
    name.textContent = accountNames.get(id) || 'Other devices';
    header.append(name);
    if (bridges.get(id)) {
      let route = [...accountRoutes].find(([, account]) => account === id)?.[0];
      if (!route) {
        route = 'enroll/linked/' + newRequestId();
        accountRoutes.set(route, id);
      }
      const add = document.createElement('a');
      add.href = '#' + route;
      add.className = 'add-linked';
      add.textContent = 'Add linked device';
      add.setAttribute('aria-label', 'Add linked device to ' + name.textContent);
      header.append(add);
    }
    const bridge = document.createElement('p');
    bridge.className = 'note';
    bridge.textContent = bridges.get(id)
      ? 'Paired with CollieSocket on this computer'
      : 'CollieSocket couldn’t verify this account’s pairing';
    const receivers = document.createElement('ul');
    receivers.className = 'device-list';
    groups.set(id, receivers);
    card.append(header, bridge);
    if (!list.querySelector('.collie-invite') && bridges.get(id) && devices.some(d => d.account_id === id && d.mode === 'molly_primary') &&
        !devices.some(d => d.account_id === id && d.active && modeText(d) === encryptedPush)) {
      const tip = $('collie-invite').content.cloneNode(true);
      tip.querySelector('.mirror-open').hidden = !desktopTransport;
      const message = tip.querySelector('[role="status"]');
      if (desktopTransport) for (const link of tip.querySelectorAll('a')) {
        link.addEventListener('click', async event => {
          event.preventDefault();
          message.hidden = true;
          try {
            await invoke('open_collie_download', { url: link.href });
          } catch {
            message.textContent = 'Open this address in your browser: ' + link.href;
            message.hidden = false;
          }
        });
      }
      card.append(tip);
    }
    card.append(receivers);
    list.append(card);
  }
  const titleCounts = new Map();
  for (const device of devices) {
    const name = deviceBaseTitle(device);
    titleCounts.set(name, (titleCounts.get(name) || 0) + 1);
  }
  for (const device of devices) {
    const item = document.createElement('li');
    const heading = document.createElement('div');
    heading.className = 'row';
    const title = document.createElement('strong');
    const role = device.is_primary === true ? 'Primary phone' : device.is_primary === false ? 'Linked device' : '';
    const baseTitle = deviceBaseTitle(device);
    title.textContent = titleCounts.get(baseTitle) > 1 && device.receiver_id
      ? `${baseTitle} · …${device.receiver_id.slice(-8)}` : baseTitle;
    const badge = document.createElement('span');
    const mode = modeText(device);
    badge.className = modeBadgeClass(mode);
    badge.textContent = mode;
    heading.append(title, badge);
    const endpoint = document.createElement('p');
    const activity = device.mode === 'molly_primary' && !st?.molly_origin ? 'Molly notifications off'
      : device.mode === 'molly_primary' && device.active ? 'Registered' : deviceStateText(device);
    const originText = device.endpoint_origin || (device.active === true ? 'Push server unverified' : '');
    endpoint.textContent = [role === baseTitle ? '' : role, activity, originText].filter(Boolean).join(' · ');
    item.append(heading, endpoint);
    if (device.state === 'provider_rejected') {
      const hint = document.createElement('p');
      hint.className = 'note';
      hint.textContent = 'The push server rejected notifications for this device. Check ntfy and your push server settings.';
      item.append(hint);
    } else if (device.state === 'stale') {
      const hint = document.createElement('p');
      hint.className = 'note';
      hint.textContent = 'This device has not updated recently. Check ntfy and Collie IM on the device.';
      item.append(hint);
    }
    if (device.mode === 'encrypted_v4' && device.active === true && device.account_id && device.receiver_id) {
      const accessibleName = titleCounts.get(baseTitle) > 1
        ? `${baseTitle} (ID ending in ${device.receiver_id.slice(-8)})`
        : baseTitle;
      const revoke = document.createElement('button');
      revoke.className = 'secondary device-revoke';
      revoke.type = 'button';
      revoke.textContent = 'Revoke push access';
      revoke.setAttribute('aria-label', `Revoke push access for ${accessibleName}`);
      revoke.addEventListener('click', async () => {
        const prompt = `Revoke push access for ${accessibleName}?\n\nCollieSocket will stop sending notifications to this device.`;
        if (!window.confirm(prompt)) return;
        revoke.disabled = true;
        feedback('devices-result', '');
        try {
          await invoke('enrollment_revoke', { accountId: device.account_id, receiverId: device.receiver_id });
          feedback('devices-result', `Push access revoked for ${accessibleName}.`, 'ok');
          await refreshHosting();
        } catch {
          feedback('devices-result', `Could not revoke push access for ${accessibleName}. Refresh the device list and try again.`, 'bad');
        } finally { revoke.disabled = false; }
      });
      item.append(revoke);
      const distinctAccounts = new Set(devices.map(d => d.account_id).filter(Boolean));
      const recoveryBox = document.createElement('div');
      recoveryBox.className = 'device-recovery';
      recoveryBox.dataset.capability = 'desktop';
      recoveryBox.hidden = !desktopTransport;
      if (distinctAccounts.size > 1) {
        const multiNote = document.createElement('p');
        multiNote.className = 'note';
        multiNote.textContent = 'Lost-device recovery currently supports only one Signal account per CollieSocket setup.';
        recoveryBox.append(multiNote);
      } else {
        const details = document.createElement('details');
        details.className = 'device-recovery-details';
        const summary = document.createElement('summary');
        summary.textContent = 'Lost-device recovery';
        const recKey = recoveryDeviceKey(device);
        const savedDraft = recoveryDrafts.get(recKey) || {};
        const draft = {
          product: savedDraft.product ?? device.product ?? 'collieim-android',
          installationId: savedDraft.installationId ?? device.installation_id ?? '',
          generation: savedDraft.generation ?? String(device.enrollment_generation ?? 1),
          deliveryMode: savedDraft.deliveryMode ?? 'bounded_ttl',
          ttlSeconds: savedDraft.ttlSeconds ?? '3600',
          open: savedDraft.open ?? false
        };
        details.open = !!draft.open;
        details.addEventListener('toggle', () => {
          draft.open = details.open;
          recoveryDrafts.set(recKey, draft);
        });

        const fields = document.createElement('div');
        fields.className = 'fields device-recovery-fields';

        const productLabel = document.createElement('label');
        productLabel.textContent = 'App edition (product)';
        const productInput = document.createElement('input');
        productInput.type = 'text';
        productInput.setAttribute('list', 'recovery-products');
        productInput.autocomplete = 'off';
        productInput.spellcheck = false;
        productInput.value = draft.product;
        productLabel.append(productInput);

        const installLabel = document.createElement('label');
        installLabel.textContent = 'Installation ID';
        const installInput = document.createElement('input');
        installInput.type = 'text';
        installInput.placeholder = 'UUIDv4 from Collie IM';
        installInput.autocomplete = 'off';
        installInput.spellcheck = false;
        installInput.value = draft.installationId;
        installLabel.append(installInput);

        const genLabel = document.createElement('label');
        genLabel.textContent = 'Enrollment generation';
        const genInput = document.createElement('input');
        genInput.type = 'number';
        genInput.min = '1';
        genInput.step = '1';
        genInput.value = draft.generation;
        genLabel.append(genInput);

        const modeLabel = document.createElement('label');
        modeLabel.textContent = 'Delivery mode';
        const modeSelect = document.createElement('select');
        for (const [modeVal, label] of [
          ['bounded_ttl', 'Bounded TTL (lock or erase, up to 24h)'],
          ['until_reconnect', 'Until reconnect (erase only, no fixed TTL)']
        ]) {
          const opt = document.createElement('option');
          opt.value = modeVal;
          opt.textContent = label;
          modeSelect.append(opt);
        }
        modeSelect.value = draft.deliveryMode;
        modeLabel.append(modeSelect);

        const ttlLabel = document.createElement('label');
        ttlLabel.textContent = 'Delivery window (up to 24h)';
        const ttlSelect = document.createElement('select');
        for (const [secs, label] of [['3600', '1 hour (3600s)'], ['21600', '6 hours (21600s)'], ['86400', '24 hours (86400s)']]) {
          const opt = document.createElement('option');
          opt.value = secs;
          opt.textContent = label;
          ttlSelect.append(opt);
        }
        ttlSelect.value = draft.ttlSeconds;
        ttlLabel.append(ttlSelect);

        const modeNote = document.createElement('p');
        modeNote.className = 'note';
        modeNote.textContent = 'Until-reconnect delivery is erase-only and requires prior consent on the linked device. Select Bounded TTL to send a lock command.';

        fields.append(productLabel, installLabel, genLabel, modeLabel, ttlLabel);

        const actions = document.createElement('div');
        actions.className = 'row';
        const lockBtn = document.createElement('button');
        lockBtn.type = 'button';
        lockBtn.className = 'secondary device-recovery-lock';
        lockBtn.textContent = 'Lock device';
        lockBtn.setAttribute('aria-label', `Lock linked device ${accessibleName}`);

        const eraseBtn = document.createElement('button');
        eraseBtn.type = 'button';
        eraseBtn.className = 'danger device-recovery-erase';
        eraseBtn.textContent = 'Erase device…';
        eraseBtn.setAttribute('aria-label', `Erase linked device ${accessibleName}`);
        actions.append(lockBtn, eraseBtn);

        const syncModeState = () => {
          const untilReconnect = modeSelect.value === 'until_reconnect';
          ttlSelect.disabled = untilReconnect;
          modeNote.hidden = !untilReconnect;
          lockBtn.dataset.modeDisabled = untilReconnect ? '1' : '';
          lockBtn.disabled = untilReconnect || recoveryBusy || pendingActions.size > 0 || kupBusy || hostingStatusUncertain || pairingRetirementBusy;
        };
        const syncDraft = () => {
          draft.product = productInput.value;
          draft.installationId = installInput.value;
          draft.generation = genInput.value;
          draft.deliveryMode = modeSelect.value;
          draft.ttlSeconds = ttlSelect.value;
          recoveryDrafts.set(recKey, draft);
          syncModeState();
        };
        for (const input of [productInput, installInput, genInput, modeSelect, ttlSelect]) {
          input.addEventListener('input', syncDraft);
          input.addEventListener('change', syncDraft);
        }
        syncModeState();

        const msg = document.createElement('p');
        msg.setAttribute('role', 'status');
        msg.hidden = true;

        const statusBox = document.createElement('div');
        statusBox.className = 'device-recovery-status';
        const renderRecoveryStatus = (res) => {
          statusBox.replaceChildren();
          if (!res) {
            statusBox.hidden = true;
            return;
          }
          statusBox.hidden = false;
          const stateLine = document.createElement('p');
          const stateBadge = document.createElement('strong');
          stateBadge.textContent = res.state;
          stateLine.append(stateBadge, ' — ', recoveryDeliveryText(res.state));
          const metaLine = document.createElement('p');
          metaLine.className = 'note';
          const parts = [`Command: ${res.command_id}`];
          if (res.delivery_mode) parts.push(`Mode: ${res.delivery_mode}`);
          if (typeof res.expires_at === 'number' && res.expires_at > 0) {
            const utc = new Date(res.expires_at * 1000).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
            parts.push(`Expires: ${utc}`);
          } else if (res.delivery_mode === 'until_reconnect') {
            parts.push('Expires: until reconnect');
          }
          if (typeof res.http_status === 'number') parts.push(`HTTP ${res.http_status}`);
          metaLine.textContent = parts.join(' · ');
          const cancelNoteText = recoveryCancelNotes.get(recKey);
          const checkRow = document.createElement('p');
          checkRow.className = 'row';
          const checkBtn = document.createElement('button');
          checkBtn.type = 'button';
          checkBtn.className = 'secondary device-recovery-check';
          checkBtn.textContent = 'Refresh delivery status';
          checkBtn.addEventListener('click', async () => {
            if (recoveryBusy) return;
            recoveryBusy = true;
            syncHostControls();
            msg.hidden = true;
            try {
              const updated = await invoke('recovery_status', { commandId: res.command_id });
              const merged = { ...res, ...updated, device_receipt_verified: false };
              recoveryResults.set(recKey, merged);
              renderRecoveryStatus(merged);
            } catch (error) {
              msg.className = 'bad';
              msg.textContent = errorDetail(error) || 'Could not refresh delivery status.';
              msg.hidden = false;
            } finally {
              recoveryBusy = false;
              syncHostControls();
            }
          });
          checkRow.append(checkBtn);
          if (res.state === 'queued' || res.state === 'accepted_by_provider') {
            const cancelBtn = document.createElement('button');
            cancelBtn.type = 'button';
            cancelBtn.className = 'secondary device-recovery-cancel';
            cancelBtn.textContent = 'Cancel pending command';
            cancelBtn.addEventListener('click', async () => {
              if (recoveryBusy) return;
              recoveryBusy = true;
              syncHostControls();
              msg.hidden = true;
              try {
                const cancelled = await invoke('recovery_cancel', { commandId: res.command_id });
                const note = `${cancelled.warning} (cancelled_on_relay=${cancelled.cancelled_on_relay}, device_cancelled_verified=false).`;
                recoveryCancelNotes.set(recKey, note);
                const next = cancelled.cancelled_on_relay
                  ? { ...res, state: 'cancelled', device_receipt_verified: false }
                  : res;
                recoveryResults.set(recKey, next);
                renderRecoveryStatus(next);
              } catch (error) {
                msg.className = 'bad';
                msg.textContent = errorDetail(error) || 'Could not cancel recovery command.';
                msg.hidden = false;
              } finally {
                recoveryBusy = false;
                syncHostControls();
              }
            });
            checkRow.append(cancelBtn);
          }
          statusBox.append(stateLine, metaLine);
          if (cancelNoteText) {
            const cancelNote = document.createElement('p');
            cancelNote.className = 'note';
            cancelNote.textContent = cancelNoteText;
            statusBox.append(cancelNote);
          }
          statusBox.append(checkRow);
        };
        renderRecoveryStatus(recoveryResults.get(recKey));

        const readValidatedInputs = (forAction) => {
          msg.hidden = true;
          if (!recoveryKeyInfo) {
            msg.className = 'bad';
            msg.textContent = 'Create an owner recovery key above before sending a lock or erase command.';
            msg.hidden = false;
            return null;
          }
          const product = productInput.value.trim();
          const installationId = installInput.value.trim().toLowerCase();
          const generation = Number(genInput.value);
          const deliveryMode = modeSelect.value === 'until_reconnect' ? 'until_reconnect' : 'bounded_ttl';
          const ttlSeconds = deliveryMode === 'bounded_ttl' ? Number(ttlSelect.value) : null;
          if (deliveryMode === 'until_reconnect' && forAction !== 'erase') {
            msg.className = 'bad';
            msg.textContent = 'Until-reconnect delivery is only allowed for erase commands (lock requires Bounded TTL).';
            msg.hidden = false;
            return null;
          }
          if (!product || !/^[a-z0-9][a-z0-9._-]{0,63}$/.test(product)) {
            msg.className = 'bad';
            msg.textContent = 'Enter a valid product identifier (for example collieim-android).';
            msg.hidden = false;
            return null;
          }
          if (!isValidUuidV4(installationId)) {
            msg.className = 'bad';
            msg.textContent = 'Enter the valid lowercase UUIDv4 installation ID from Collie IM.';
            msg.hidden = false;
            return null;
          }
          if (!Number.isInteger(generation) || generation < 1) {
            msg.className = 'bad';
            msg.textContent = 'Enrollment generation must be a whole number of 1 or higher.';
            msg.hidden = false;
            return null;
          }
          if (deliveryMode === 'bounded_ttl' && (!Number.isInteger(ttlSeconds) || ttlSeconds < 1 || ttlSeconds > 86400)) {
            msg.className = 'bad';
            msg.textContent = 'Delivery window must be between 1 second and 24 hours (86400s).';
            msg.hidden = false;
            return null;
          }
          return { product, installationId, generation, deliveryMode, ttlSeconds };
        };

        lockBtn.addEventListener('click', async ({ currentTarget }) => {
          if (recoveryBusy) return;
          const params = readValidatedInputs('lock');
          if (!params) return;
          const expiry = formatExpiryPreview(params.ttlSeconds);
          const passphrase = await confirmRecoveryLock({
            title: `Lock ${accessibleName}?`,
            trigger: currentTarget,
            paragraphs: [
              `Product: ${params.product}`,
              `Installation ID: ${params.installationId}`,
              `Enrollment generation: ${params.generation}`,
              `Delivery mode: bounded_ttl · ${params.ttlSeconds}s (up to 24h) · expires ${expiry.utc} (Unix ${expiry.expiresAt})`,
              'CollieSocket will encrypt and forward the signed lock command to the push server. Push server acceptance is not proof that the linked device received or ran it.'
            ]
          });
          if (!passphrase) return;
          recoveryBusy = true;
          syncHostControls();
          msg.hidden = true;
          try {
            const res = await invoke('recovery_lock', {
              accountId: device.account_id,
              receiverId: device.receiver_id,
              product: params.product,
              installationId: params.installationId,
              enrollmentGeneration: params.generation,
              deliveryMode: params.deliveryMode,
              ttlSeconds: params.ttlSeconds,
              passphrase
            });
            recoveryCancelNotes.delete(recKey);
            recoveryResults.set(recKey, res);
            renderRecoveryStatus(res);
          } catch (error) {
            msg.className = 'bad';
            msg.textContent = errorDetail(error) || 'Could not send lock command.';
            msg.hidden = false;
          } finally {
            recoveryBusy = false;
            syncHostControls();
          }
        });

        eraseBtn.addEventListener('click', async ({ currentTarget }) => {
          if (recoveryBusy) return;
          const params = readValidatedInputs('erase');
          if (!params) return;
          const windowSummary = params.deliveryMode === 'until_reconnect'
            ? 'Delivery mode: until_reconnect (erase-only; queued until device reconnects or cancelled)'
            : (() => {
              const expiry = formatExpiryPreview(params.ttlSeconds);
              return `Delivery mode: bounded_ttl · ${params.ttlSeconds}s (up to 24h) · expires ${expiry.utc} (Unix ${expiry.expiresAt})`;
            })();
          const exactLabel = device.label?.trim() || '';
          const allowedConfirmations = exactLabel ? [exactLabel, params.installationId] : [params.installationId];
          const expectedHint = exactLabel ? `${exactLabel} or ${params.installationId}` : params.installationId;
          const unlocked = await confirmRecoveryErase({
            title: `Erase ${accessibleName}?`,
            trigger: currentTarget,
            allowedConfirmations,
            expectedHint,
            paragraphs: [
              'Every local Collie account in this installation will be cleared. Nothing deletes the Signal account, linked peers, external backups, exports, or other apps.',
              `Product: ${params.product} · Installation ID: ${params.installationId} · Generation: ${params.generation}`,
              windowSummary,
              'Push server acceptance is not proof that the linked device received or erased its data.'
            ]
          });
          if (!unlocked) return;
          recoveryBusy = true;
          syncHostControls();
          msg.hidden = true;
          try {
            const res = await invoke('recovery_erase', {
              accountId: device.account_id,
              receiverId: device.receiver_id,
              product: params.product,
              installationId: params.installationId,
              enrollmentGeneration: params.generation,
              deliveryMode: params.deliveryMode,
              ttlSeconds: params.ttlSeconds,
              confirmation: unlocked.confirmation,
              passphrase: unlocked.passphrase
            });
            recoveryCancelNotes.delete(recKey);
            recoveryResults.set(recKey, res);
            renderRecoveryStatus(res);
          } catch (error) {
            msg.className = 'bad';
            msg.textContent = errorDetail(error) || 'Could not send erase command.';
            msg.hidden = false;
          } finally {
            recoveryBusy = false;
            syncHostControls();
          }
        });

        details.append(summary, fields, modeNote, actions, msg, statusBox);
        recoveryBox.append(details);
      }
      item.append(recoveryBox);
    }
    groups.get(device.account_id).append(item);
  }
}

let hosting;
let hostingStatusAt = 0;
let hostingStatusUncertain = false;
let stopAwaitingConfirmation = false;
const pendingActions = new Set();
let pairingRetirementBusy = false;
let hostingPollSeq = 0;
let hostingPollActive = false;
let hostingStateEpoch = 0;

function syncHostControls() {
  const lifecycle = pendingActions.has('lifecycle');
  const route = pendingActions.has('route');
  const local = pendingActions.has('local');
  const any = pendingActions.size > 0 || kupBusy || hostingStatusUncertain || pairingRetirementBusy;
  $('start-stop').disabled = any;
  $('relay-toggle').disabled = any || !hosting;
  $('local-toggle').disabled = any || !hosting;
  for (const id of ['remote-clear', 'remote-change']) if ($(id)) $(id).disabled = any;
  if ($('remote-check')) $('remote-check').disabled = lifecycle || route || hosting?.remote?.active === false;
  $('remote-save').disabled = any || !routeKind();
  $('remote-cancel').disabled = any;
  for (const id of ['kup-set', 'kup-restore']) if ($(id)) $(id).disabled = any || !kup || kup.state === 'not_running' || kup.state === 'error';
  for (const button of document.querySelectorAll('.device-revoke')) button.disabled = any;
  for (const button of document.querySelectorAll('.device-recovery-lock, .device-recovery-erase, .device-recovery-check, .device-recovery-cancel')) {
    button.disabled = any || recoveryBusy || button.dataset.modeDisabled === '1';
  }
  if ($('recovery-keygen')) $('recovery-keygen').disabled = recoveryBusy;
  if ($('recovery-enroll-toggle')) $('recovery-enroll-toggle').disabled = recoveryBusy;
  if ($('recovery-receipt-load')) $('recovery-receipt-load').disabled = recoveryBusy;
  if ($('recovery-reachability-refresh')) $('recovery-reachability-refresh').disabled = recoveryBusy;
  if ($('recovery-enroll-submit')) {
    $('recovery-enroll-submit').disabled = recoveryBusy || !inspectedReceiptState || !$('recovery-receipt-confirm')?.checked;
  }
  if (desktopTransport) showBarkup(hosting);
  updatePairingControls();
}

let lastRecoveryReachabilityRouteUrl;
function showHosting(st) {
  hosting = st;
  if (desktopTransport) {
    const nextRouteUrl = st?.remote?.public_url || null;
    if (nextRouteUrl !== lastRecoveryReachabilityRouteUrl) {
      lastRecoveryReachabilityRouteUrl = nextRouteUrl;
      void refreshRecoveryReachability();
    }
  }
  if (st && pairingSession && pairingBoundRouteFingerprint !== null
    && pairingBoundRouteFingerprint !== routeFingerprint(st)) {
    const staleSession = pairingSession;
    retirePairing();
    pairingBoundRouteFingerprint = null;
    feedback('pair-msg', 'The saved push server changed in another Pack client. Checking whether the old QR is still active…', 'bad');
    void reconcileStalePairing(staleSession);
  }
  if (activeConfirm?.guard && !activeConfirm.guard()) finishConfirm(false);
  const remote = st?.remote;
  const local = st?.local_provider_enabled;

  if (!st) {
    const [text, cls] = unavailableSummary();
    say($('colliesocket'), text, cls);
    say($('whistle'), text, cls);
    say($('phone-server-config'), 'Push server configuration cannot be checked until Pack status is available.', cls);
    say($('phone-whistle-status'), text, cls);
    say($('kde-whistle-status'), desktopTransport ? text : 'Desktop-only job', cls);
  } else {
    say($('colliesocket'), ...sidecarText(st.colliesocket, { paused: !st.relay_enabled }));
    say($('whistle'), ...(local ? (st.whistle.responding ? ['Ready', 'ok'] : sidecarText(st.whistle)) : ['Off', '']));
    const phoneConfig = remote ? `Pack push server saved: ${remote.public_url}` : 'Host your own push server here if you want to use this computer for delivery.';
    say($('phone-server-config'), phoneConfig);
    const phoneStatus = !remote ? ['Off (optional)', '']
      : remote.active === false ? ['Saved configuration · unavailable', 'bad']
      : remote.provider?.responding ? ['Ready', 'ok'] : sidecarText(remote.provider);
    say($('phone-whistle-status'), ...phoneStatus);
    const kdeStatus = !desktopTransport ? ['Desktop-only job', '']
      : !local ? ['Off', '']
      : st.whistle?.responding ? ['Ready on this computer', 'ok'] : sidecarText(st.whistle);
    say($('kde-whistle-status'), ...kdeStatus);
  }

  const devicesVerified = st?.devices_verified === true;
  const paired = st?.enrolled === true || (st?.devices || []).some(d => d.active === true);
  const offerSetup = !!st && hostingState === 'running' && !hostingStatusUncertain && devicesVerified && !paired;
  $('setup-cta').hidden = !offerSetup;
  $('paired-help').hidden = !(st && hostingState === 'running' && !hostingStatusUncertain && devicesVerified && paired);
  if (offerSetup) {
    const configured = !!remote;
    const ready = configured && remote.active !== false && remote.provider?.responding === true;
    $('setup-cta-copy').textContent = configured
      ? ready ? `Pack’s push server is ready at ${remote.public_url}. Continue by configuring ntfy.`
        : `Pack’s push server is saved at ${remote.public_url}, but is unavailable. Recover it before configuring ntfy.`
      : 'Already using ntfy? You can keep your push server.';
    $('start-phone-setup').textContent = configured && ready ? 'Continue phone setup' : configured ? 'Recover phone setup' : 'Guided phone setup';
    $('start-phone-setup').href = setupHash(configured && ready ? 'ntfy' : 'pushes');
  }

  const provider = {
    this_computer: ['Using this computer', 'route-state ok'],
    external: ['Using an external push server', 'route-state'],
    different_origin: ['Using a different push server', 'route-state bad'],
    public_unavailable: ['Public server starting or unavailable', 'route-state bad'],
    no_active_device: ['Waiting for a paired device', 'route-state'],
    unverified: ['Push server unverified', 'route-state']
  };
  const routeState = st ? (provider[st.phone_provider] || provider.unverified)
    : hostingState === 'loading' ? ['Checking…', 'route-state']
    : hostingState === 'auth_required' ? ['Sign in to check', 'route-state']
    : hostingState === 'auth_rejected' ? ['Session token rejected', 'route-state bad']
    : hostingState === 'unreachable' ? ['Web server unreachable', 'route-state bad']
    : ['Background services stopped', 'route-state'];
  say($('provider-route'), routeState[0], routeState[1]);

  const policyNote = remote?.endpoint_policy === 'allow_external'
    ? 'External push servers are currently allowed by CollieSocket’s configuration.'
    : `Pack currently allows only its own public push server. Point ntfy at ${remote?.public_url} and pair again, or allow external push servers in Collie Whistle & public access.`;
  let warning = '';
  if (remote && st.phone_provider === 'different_origin') {
    warning = `At least one paired device is set up to receive push from a server other than ${remote.public_url}. ${policyNote}`;
  } else if (remote && st.phone_provider === 'unverified' && st.enrolled) {
    warning = `Pack cannot verify whether your phone is set up to receive push from ${remote.public_url}.`;
  } else if (remote && st.phone_provider === 'public_unavailable') {
    warning = `Your phone is set up for ${remote.public_url}, but Pack’s public push server is not ready yet. Check Collie Whistle & public access.`;
  }
  $('provider-warning').textContent = warning;
  $('provider-warning').hidden = !warning;

  const customize = (id, visible, label) => {
    $(id).hidden = !visible;
    $(id).textContent = label;
  };
  customize('relay-toggle', !!st, st?.relay_enabled ? 'Pause CollieSocket' : 'Resume CollieSocket');
  customize('local-toggle', !!st, local ? 'Turn off local server' : 'Turn on local server');
  customize('start-stop', desktopTransport || (!!webToken && !['loading', 'unreachable'].includes(hostingState)), st ? 'Stop all background services' : 'Start background services');

  const bgText = hostingState === 'loading' ? 'Checking background services…'
    : hostingState === 'auth_required' ? 'Sign in with the session token printed by collie-pack-headless web to manage background services.'
    : hostingState === 'auth_rejected' ? 'That session token was rejected. Select Sign in with token and paste the current token from collie-pack-headless web.'
    : hostingState === 'unreachable' && !st ? 'Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.'
    : st ? (hostingStatusUncertain
      ? `Showing last known status from ${Math.max(1, Math.floor((Date.now() - hostingStatusAt) / 1000))} seconds ago; the latest check failed, so the current service state is unknown.`
      : desktopTransport
      ? (kdeDesktop ? 'Hosting continues when you close this window. Reopen Pack from the system tray.' : 'Hosting continues when you close this window. Reopen Collie Pack to manage it.')
      : 'Background services are running. Closing this browser tab leaves hosting active.')
    : (desktopTransport
      ? 'Background services are stopped for this session. Start them here, or reopen Pack to start them again (start at login also starts them on your next login if enabled).'
      : 'Background services are stopped for this session. Select Start background services to start hosting again.');
  say($('background-state'), bgText, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'note background-state bad' : 'note background-state');

  showDevices(st);
  showRemote(remote, !!st);
  updatePairingControls();
  updateKupControls();
  syncHostControls();
  if (view === 'setup') renderSetup();
}

let barkupPairing = false;
let barkupExpiry = 0;
let barkupPid;
let barkupRoute;
let barkupRequest = 0;

function clearBarkupOffer() {
  barkupRequest++;
  barkupExpiry = 0;
  $('barkup-phone-box').hidden = true;
  $('barkup-qr').replaceChildren();
  $('barkup-payload').value = '';
  $('barkup-offer').hidden = true;
}

function showBarkup(st) {
  const barkup = st?.barkup;
  const ready = barkup?.service?.responding === true;
  const [label, style] = hostingState === 'loading' ? ['Checking…', '']
    : !st ? ['Stopped — start background services to manage Barkup.', '']
    : !barkup ? ['Restart background services to manage Barkup.', '']
    : !barkup.available ? ['Unavailable — the Collie Barkup binary was not found in this install.', 'bad']
    : !barkup.enabled ? ['Off', '']
    : ready ? [barkup.phone ? 'Phone access configured' : 'Ready on this computer', 'ok']
    : !barkup.service ? ['Could not start — check local logs.', 'bad']
    : sidecarText(barkup.service);
  say($('barkup-status'), label, style);
  $('barkup-details').hidden = !barkup;
  $('barkup-location').hidden = !barkup;
  $('barkup-path').textContent = barkup?.data_dir || '';
  $('barkup-toggle').textContent = barkup?.enabled ? 'Stop backup server' : 'Start for local apps only';
  $('barkup-help').hidden = !!barkup?.enabled;
  $('barkup-phone').hidden = !!barkup?.enabled && !barkup.phone;
  $('barkup-phone').textContent = !barkup?.enabled ? 'Enable phone backups'
    : !$('barkup-phone-box').hidden ? 'Hide QR code' : 'Pair a phone';
  $('barkup-toggle').disabled = pendingActions.size > 0 || kupBusy || hostingStatusUncertain || barkupPairing || pairingRetirementBusy || !(barkup?.enabled || barkup?.available);
  $('barkup-phone').disabled = $('barkup-toggle').disabled || (barkup?.enabled && (!ready || !$('barkup-offer').hidden));
  const tunnel = $('barkup-tunnel');
  const origin = st?.remote?.public_url;
  $('barkup-access').hidden = !barkup?.enabled || !barkup.phone;
  tunnel.checked = barkup?.tunnel === true;
  tunnel.disabled = $('barkup-toggle').disabled || (!origin && !tunnel.checked);
  $('barkup-route').hidden = !!origin;
  $('barkup-tunnel-help').textContent = origin
    ? `Use your notification tunnel at ${origin} for encrypted backups. Scan a fresh QR after enabling access or changing the hostname.`
    : 'Set up a public notification route first. Private network backups do not need a tunnel.';
  const route = tunnel.checked ? origin : null;
  if (route !== barkupRoute) clearBarkupOffer();
  barkupRoute = route;
  $('barkup-pair').hidden = !barkup?.enabled;
  if (!ready || (barkupPid !== undefined && barkupPid !== barkup?.service?.pid)) clearBarkupOffer();
  barkupPid = barkup?.service?.pid;
  $('barkup-pair').disabled = pendingActions.size > 0 || kupBusy || hostingStatusUncertain || barkupPairing || pairingRetirementBusy || !ready || barkupExpiry > Date.now();
}

function updateBarkupClock() {
  if (!barkupExpiry) return;
  const remaining = Math.ceil((barkupExpiry - Date.now()) / 1000);
  if (remaining <= 0) {
    clearBarkupOffer();
    showBarkup(hosting);
    feedback('barkup-message', 'Code expired. Create a new code to try again.');
    return;
  }
  $('barkup-phone-expiry').textContent = $('barkup-expiry').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}

$('barkup-details').addEventListener('toggle', () => {
  if (!$('barkup-details').open && (barkupPairing === 'local' || !$('barkup-offer').hidden)) {
    feedback('barkup-message', '');
    clearBarkupOffer();
    showBarkup(hosting);
  }
});
$('barkup-toggle').addEventListener('click', () => {
  if (hostingStatusUncertain) return;
  const turningOn = !hosting?.barkup?.enabled;
  clearBarkupOffer();
  hostAction('barkup', $('barkup-toggle'), 'barkup-message', 'set_barkup', { enabled: turningOn }, {
    success: turningOn
      ? 'Open local setup to connect a backup app.'
      : 'Server stopped. Your backups are still on this computer.',
    failurePrefix: turningOn ? 'Could not turn on Collie Barkup' : 'Could not turn off Collie Barkup'
  });
});
$('barkup-tunnel').addEventListener('change', ({ currentTarget }) => {
  const tunnel = currentTarget.checked;
  clearBarkupOffer();
  hostAction('barkup', currentTarget, 'barkup-message', 'set_barkup', { enabled: true, phone: true, tunnel }, {
    success: tunnel ? 'Away access enabled. Pair your phone again with a fresh QR code.' : 'Phone backups now use your private network only.',
    failurePrefix: 'Could not change backup access'
  });
});
$('barkup-phone').addEventListener('click', async () => {
  if (!hosting?.barkup?.enabled) {
    await hostAction('barkup', $('barkup-phone'), 'barkup-message', 'set_barkup', { enabled: true, phone: true, tunnel: false }, {
      success: 'When ready, select Pair a phone to show a one-time QR code.'
    });
  } else if (!$('barkup-phone-box').hidden) {
    clearBarkupOffer();
    showBarkup(hosting);
  } else {
    await createBarkupCode(true);
  }
});
$('barkup-pair').addEventListener('click', () => createBarkupCode(false));
async function createBarkupCode(phone) {
  if (hostingStatusUncertain || pairingRetirementBusy || pendingActions.size > 0 || kupBusy) return;
  barkupPairing = phone ? 'phone' : 'local';
  showBarkup(hosting);
  const request = ++barkupRequest;
  feedback('barkup-message', 'Creating a one-time code…');
  try {
    const offer = await invoke(phone ? 'barkup_phone_pair' : 'barkup_pair_create');
    if (request !== barkupRequest || view !== 'hosting' || !hosting?.barkup?.service?.responding) return;
    const expiry = Date.parse(offer.expires_at);
    if (!Number.isFinite(expiry) || expiry <= Date.now()) throw new Error('Invalid expiry');
    barkupExpiry = expiry;
    if (phone) {
      drawPairingQr(offer.size, offer.path, $('barkup-qr'));
      $('barkup-phone-box').hidden = false;
    } else {
      $('barkup-payload').value = JSON.stringify(offer);
      $('barkup-offer').hidden = false;
    }
    feedback('barkup-message', '');
    updateBarkupClock();
  } catch (error) {
    if (request === barkupRequest) {
      const detail = errorDetail(error);
      feedback('barkup-message', detail && detail !== 'Invalid expiry'
        ? `Could not create a pairing code: ${detail}`
        : 'Could not create a pairing code. Check that Barkup is ready and try again.', 'bad');
    }
  } finally {
    barkupPairing = false;
    showBarkup(hosting);
  }
}
$('barkup-copy').addEventListener('click', async () => {
  updateBarkupClock();
  if (!barkupExpiry) return;
  const payload = $('barkup-payload');
  try {
    await navigator.clipboard.writeText(payload.value);
    feedback('barkup-message', 'Code copied.', 'ok');
  } catch {
    payload.focus();
    payload.select();
    feedback('barkup-message', 'Clipboard access is unavailable. Press Ctrl+C to copy the selected code.');
  }
});

async function refreshHosting({ force = false, expectedEpoch } = {}) {
  if (!force && (pendingActions.size > 0 || hostingPollActive)) return 'skipped';
  if (!desktopTransport && !webToken) {
    hostingState = webAuthRejected ? 'auth_rejected' : 'auth_required';
    showHosting(null);
    return hostingState;
  }
  const pollId = ++hostingPollSeq;
  const startStateEpoch = hostingStateEpoch;
  hostingPollActive = true;
  try {
    const st = await invoke('supervisor_status');
    if (pollId !== hostingPollSeq || (!force && startStateEpoch !== hostingStateEpoch) || pendingActions.size > 0
      || (expectedEpoch !== undefined && expectedEpoch !== webAuthEpoch)) return 'stale';
    webAuthRejected = false;
    hostingState = st ? 'running' : 'stopped';
    hostingStatusAt = Date.now();
    hostingStatusUncertain = false;
    if (stopAwaitingConfirmation && !st) {
      stopAwaitingConfirmation = false;
      feedback('services-message', desktopTransport
        ? 'Background services stopped for this session. Reopening Collie Pack or logging in with start at login enabled will start them again.'
        : 'Background services stopped for this session.', 'ok');
    }
    showHosting(st);
    return 'ok';
  } catch (error) {
    if (error?.code === 'stale_auth' || pollId !== hostingPollSeq
      || (!force && startStateEpoch !== hostingStateEpoch) || pendingActions.size > 0
      || (expectedEpoch !== undefined && expectedEpoch !== webAuthEpoch)) return 'stale';
    hostingState = error?.code === 'auth_rejected' ? 'auth_rejected'
      : error?.code === 'unreachable' ? 'unreachable'
      : error?.code === 'auth_required' ? 'auth_required'
      : errorDetail(error).includes('supervisor is not running') ? 'stopped'
      : hosting ? hostingState : 'unreachable';
    if (stopAwaitingConfirmation && hostingState === 'stopped') {
      stopAwaitingConfirmation = false;
      feedback('services-message', desktopTransport
        ? 'Background services stopped for this session. Reopening Collie Pack or logging in with start at login enabled will start them again.'
        : 'Background services stopped for this session.', 'ok');
    }
    if (pendingActions.size === 0) {
      if (error?.code === 'auth_rejected' || error?.code === 'auth_required') {
        hostingStatusUncertain = false;
        showHosting(null);
      } else if (hosting) {
        hostingStatusUncertain = true;
        showHosting(hosting);
      } else {
        hostingStatusUncertain = false;
        showHosting(null);
      }
    }
    return hostingState;
  } finally { if (pollId === hostingPollSeq) hostingPollActive = false; }
}

async function hostAction(scope, button, message, command, args, copy = {}) {
  if (pendingActions.size > 0 || kupBusy || pairingRetirementBusy) return false;
  pendingActions.add(scope);
  hostingStateEpoch++;
  button.setAttribute('aria-busy', 'true');
  syncHostControls();
  feedback(message, `${copy.pending || 'Saving service changes…'} Other service changes are temporarily unavailable until this finishes.`);
  let succeeded = false;
  let staleAuth = false;
  let failureText = '';
  try {
    const st = await invoke(command, args);
    succeeded = true;
    if (st) {
      hostingState = 'running';
      if (pendingActions.size === 1) showHosting(st);
    } else if (command === 'stop_hosting') {
      stopAwaitingConfirmation = true;
      feedback(message, 'Stop request accepted. Waiting for the supervisor to confirm that services stopped.');
    } else if (command === 'start_hosting') {
      const current = await invoke('supervisor_status');
      hostingState = current ? 'running' : 'stopped';
      showHosting(current);
    }
    if (copy.success && command !== 'stop_hosting') feedback(message, copy.success, copy.successClass ?? 'ok');
  } catch (error) {
    if (error?.code === 'stale_auth') staleAuth = true;
    const detail = errorDetail(error);
    failureText = copy.failurePrefix && detail ? `${copy.failurePrefix}: ${detail}` : detail || copy.failurePrefix || 'Action failed.';
    if (!staleAuth) feedback(message, failureText, 'bad');
  } finally {
    button.removeAttribute('aria-busy');
    pendingActions.delete(scope);
    hostingStateEpoch++;
    syncHostControls();
    if (pendingActions.size === 0 && succeeded && command !== 'stop_hosting') void refreshHosting({ force: true });
  }
  if (!succeeded && !staleAuth) {
    const refreshed = await refreshHosting({ force: true });
    if (copy.failureAfterRefresh) {
      const observed = refreshed === 'ok'
        ? hosting?.remote ? `The refreshed status shows ${hosting.remote.public_url}.` : 'The refreshed status shows no configured public server.'
        : 'Pack could not confirm the current route; the last displayed status may be out of date.';
      feedback(message, `${failureText} The route may have changed partly; ${observed}`, 'bad');
    }
  }
  return succeeded;
}
$('relay-toggle').addEventListener('click', ({ currentTarget }) => {
  if (!hosting) return;
  const enabling = !hosting.relay_enabled;
  hostAction('relay', currentTarget, 'services-message', 'set_relay', { enabled: enabling }, {
    pending: enabling ? 'Resuming CollieSocket…' : 'Pausing CollieSocket…',
    success: enabling
      ? (hosting.enrolled ? 'CollieSocket resumed.' : 'CollieSocket is ready to start once a device is paired.')
      : 'CollieSocket paused. Push servers and other services stay running.',
    failurePrefix: enabling ? 'Could not resume CollieSocket' : 'Could not pause CollieSocket'
  });
});
$('local-toggle').addEventListener('click', ({ currentTarget }) => {
  if (!hosting) return;
  const enabling = !hosting.local_provider_enabled;
  hostAction('local', currentTarget, 'kup-message', 'set_local_provider', { enabled: enabling }, {
    pending: enabling ? 'Starting local KDE push server…' : 'Stopping local KDE push server…',
    success: enabling ? 'Local KDE push server turned on.' : 'Local KDE push server turned off.',
    failurePrefix: enabling ? 'Could not start the local KDE push server' : 'Could not stop the local KDE push server'
  });
});
$('start-stop').addEventListener('click', async ({ currentTarget }) => {
  if (pendingActions.size || kupBusy) return;
  const stopping = !!hosting;
  if (stopping) {
    const supervisorPid = hosting?.supervisor_pid;
    const confirmed = await confirmAction({
      title: 'Stop background services for this session?',
      confirmLabel: 'Stop services', trigger: currentTarget,
      guard: () => !!hosting && hosting.supervisor_pid === supervisorPid,
      paragraphs: [
        desktopTransport
          ? 'This stops CollieSocket, any running Collie Whistle push servers, Pack-managed tunnels, and Collie Barkup and the system tray icon.'
          : 'This stops CollieSocket, any running Collie Whistle push servers, and Pack-managed tunnels for this session.',
        desktopTransport
          ? 'Your saved settings and paired devices stay in place. Background services will start again if you select Start background services, reopen Collie Pack, or log in with start at login enabled.'
          : 'Your saved settings and paired devices stay in place. Services stay stopped in this web UI until you select Start background services or run a collie-pack-headless command (or your system service starts them).'
      ]
    });
    if (!confirmed) return;
    const current = await refreshHosting({ force: true });
    if (current !== 'ok' || !hosting || hosting.supervisor_pid !== supervisorPid) {
      feedback('services-message', current === 'ok'
        ? 'Background service state changed while the question was open. Review the current status before stopping services; no stop request was sent.'
        : 'Pack could not confirm the current background service state. No stop request was sent; check the status and try again.', 'bad');
      if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
      return;
    }
  }
  await hostAction('lifecycle', currentTarget, 'services-message', stopping ? 'stop_hosting' : 'start_hosting', undefined, {
    pending: stopping ? 'Stopping background services…' : 'Starting background services…',
    success: stopping
      ? desktopTransport ? 'Background services stopped for this session. Reopening Collie Pack or logging in with start at login enabled will start them again.' : 'Background services stopped for this session.'
      : 'Background services started.',
    failurePrefix: stopping ? 'Could not stop background services' : 'Could not start background services'
  });
  if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
});

let kup;
let kupBusy = false;
let kupPoll = false;
function providerText(details, { isOurs = false } = {}) {
  if (isOurs) return 'Collie Pack (Ntfy · http://127.0.0.1:18080)';
  if (!details?.provider) return 'No provider selected';
  const settings = [details.url, details.url && details.auth_method && details.auth_method !== 'None' && `auth: ${details.auth_method}`].filter(Boolean);
  return settings.length ? `${details.provider} (${settings.join(', ')})` : details.provider;
}
function updateKupControls() {
  $('kup-local-endpoint').hidden = !hosting?.whistle?.responding;
  $('kup-local-warning').hidden = kup?.state !== 'ours' || !!hosting?.local_provider_enabled;
}
function showKup(k) {
  kup = k;
  const unavailable = k.state === 'not_running' || k.state === 'error';
  const text = k.state === 'not_running' ? 'KUnifiedPush is not running. Enable Push notifications in KDE System Settings.'
    : k.state === 'error' ? 'Could not read KDE push settings.'
    : providerText(k.current, { isOurs: k.state === 'ours' });
  say($('kup-text'), text, unavailable ? 'bad' : k.state === 'ours' ? 'ok' : '');
  $('kup-switch').hidden = unavailable || k.state === 'ours' || !!k.saved;
  $('kup-restore').hidden = !k.saved;
  $('kup-saved').hidden = !k.saved;
  $('kup-saved').textContent = k.saved
    ? (k.saved.provider ? `Saved KDE provider: ${providerText(k.saved)}` : 'Saved KDE setting: No provider selected')
    : '';
  $('kup-restore').textContent = k.saved?.url ? `Restore ${k.saved.url}` : 'Restore previous provider';
  updateKupControls();
  syncHostControls();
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
  if (kupBusy || pendingActions.size > 0 || hostingStatusUncertain || pairingRetirementBusy) return;
  kupBusy = true;
  feedback('kup-message', command === 'kup_restore' ? 'Restoring previous KDE provider…' : 'Switching KDE to Pack…');
  syncHostControls();
  try {
    const result = await invoke(command, args);
    showKup(result);
    if (result.message) feedback('kup-message', result.message, 'bad');
    else if (result.state === 'not_running') feedback('kup-message', 'KUnifiedPush is not running. Enable Push notifications in KDE System Settings.', 'bad');
    else feedback('kup-message', command === 'kup_restore'
      ? 'Previous KDE provider restored and Pack’s local server turned off.'
      : 'KDE switched to Pack’s local push server. KDE apps will reconnect automatically.', 'ok');
  } catch (e) {
    feedback('kup-message', `Could not update KDE push settings: ${errorDetail(e)}`, 'bad');
  } finally {
    kupBusy = false;
    if (kup) showKup(kup);
    syncHostControls();
    void refreshHosting({ force: true });
  }
}
$('kup-set').addEventListener('click', () => changeKup('kup_apply', { revision: kup.revision }));
$('kup-restore').addEventListener('click', () => changeKup('kup_restore'));

async function refreshBackground() {
  if (view !== 'kup') return;
  try {
    const b = await invoke('background_status');
    const outcome = b.outcome;
    const prior = b.last_answered;
    const saidAgo = (unix) => `${Math.max(0, Math.floor(Date.now() / 1000 - unix))} seconds ago`;
    if (b.error) {
      const session = b.last_answered_this_session ? 'earlier in this session' : 'an earlier session';
      const priorText = prior
        ? ` The last answered desktop response was from ${session} (${saidAgo(prior.reported_at_unix)}); current permission is unknown.` : '';
      say($('bg-text'), `Could not request start-at-login permission from your desktop: ${b.error}.${priorText}`, 'bad');
    } else if (outcome?.kind === 'answered' && outcome.autostart) {
      say($('bg-text'), 'Last desktop response (this session): start at login allowed. Your desktop’s autostart settings hold the live setting.', 'ok');
    } else if (outcome?.kind === 'answered' && outcome.background) {
      say($('bg-text'), 'Last desktop response (this session): background running allowed, start at login off. Check your desktop’s autostart settings to change it.');
    } else if (outcome?.kind === 'answered') {
      say($('bg-text'), 'Last desktop response (this session): start at login not allowed. Check your desktop’s autostart settings to change it.');
    } else if (outcome?.kind === 'cancelled') {
      say($('bg-text'), 'Start-at-login prompt was dismissed. Check your desktop’s autostart settings to verify or change current permission.');
    } else if (outcome?.kind === 'failed') {
      say($('bg-text'), 'Your desktop did not complete the start-at-login request. Try again or check your desktop’s autostart settings.', 'bad');
    } else if (prior) {
      const age = saidAgo(prior.reported_at_unix);
      const report = prior.autostart
        ? 'start at login allowed'
        : prior.background ? 'background running allowed, start at login off' : 'start at login not allowed';
      say($('bg-text'), `Last desktop response from an earlier session (${age}): ${report}. Current permission is unknown; check your desktop’s autostart settings or request start at login again.`);
      if (b.history_error) $('bg-text').textContent += ` The latest result could not be saved: ${b.history_error}`;
    } else if (b.asked) {
      say($('bg-text'), 'Pack cannot read current start-at-login permission from your desktop. Check your desktop’s autostart settings, or request start at login again.');
    } else {
      say($('bg-text'), 'Waiting for your desktop’s response to the first-run start-at-login request…');
    }
    if (b.history_error && outcome?.kind === 'answered') $('bg-text').textContent += ` The desktop response was received, but Pack could not save its history: ${b.history_error}`;
    if (b.flag_error) $('bg-text').textContent += ` ${b.flag_error}`;
    $('bg-ask').textContent = b.asked ? 'Request start at login again' : 'Request start at login';
  } catch {
    say($('bg-text'), 'Desktop start-at-login settings are unavailable in this environment.', 'bad');
  }
}
$('bg-ask').addEventListener('click', async ({ currentTarget }) => {
  currentTarget.disabled = true;
  say($('bg-text'), 'Requesting start-at-login permission from your desktop…');
  try { await invoke('request_background'); }
  catch { /* Refresh the desktop's reported result. */ }
  finally {
    currentTarget.disabled = false;
    if (kdeDesktop) refreshBackground();
  }
});

let editingRoute = false;
let shownRemoteUrl = null;
let remoteCheckSeq = 0;
let shownRouteIdentity = null;
let remoteMsgAuto = false;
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
  } catch (e) { $('tuns-key').textContent = `Could not load Pack’s SSH public key: ${errorDetail(e)}`; }
  finally { tunsKeyLoading = false; }
}
function updateCloudflareTokenHint() {
  const keepingSavedToken = editingRoute && hosting?.remote?.route?.kind === 'cloudflare';
  $('cf-token-note').textContent = keepingSavedToken
    ? 'Leave blank to keep the saved tunnel token.'
    : 'Paste the tunnel token from Cloudflare so Pack can connect.';
  $('cf-token').placeholder = keepingSavedToken ? 'Saved token (leave blank to keep)' : '';
}
function showRouteFields() {
  const kind = routeKind();
  for (const panel of document.querySelectorAll('[data-route]')) panel.hidden = panel.dataset.route !== kind;
  $('route-policy').hidden = !kind;
  $('remote-save').disabled = !kind;
  tunsPreview();
  if (kind === 'tuns') loadTunsKey();
  if (kind === 'cloudflare') updateCloudflareTokenHint();
}
function tunnelText(r) {
  if (!r.tunnel) {
    return r.route.kind === 'funnel'
      ? ['Managed by Tailscale on this computer', '']
      : ['Managed by your proxy or server', ''];
  }
  if (r.tunnel.state === 'running') return ['Connector running', ''];
  if (r.tunnel.last_exit && r.tunnel.last_exit !== 'stopped') {
    return [`Reconnecting (${r.tunnel.last_exit}) — check credentials and local logs`, 'bad'];
  }
  return ['Starting connector…', ''];
}
function showRemote(r, online) {
  const providerReady = r?.active !== false && r?.provider.responding === true;
  for (const node of document.querySelectorAll('[data-public-provider]')) node.hidden = !providerReady;
  if (!providerReady) hidePassword();
  const identity = r ? `${hosting?.supervisor_pid || 0}/${r.supervisor_instance || ''}/${r.route_revision || 0}` : null;
  const changed = r?.public_url !== shownRemoteUrl || identity !== shownRouteIdentity;
  if (changed) {
    remoteCheckSeq++;
    shownRemoteUrl = r?.public_url;
    shownRouteIdentity = identity;
    feedback('remote-check-msg', '');
    hidePassword();
  }
  if (r) {
    $('remote-url').textContent = r.public_url;
    $('remote-tls').textContent = r.tls_ends;
    $('remote-policy').textContent = r.endpoint_policy === 'allow_external'
      ? 'This server and other servers allowed by CollieSocket'
      : 'This public server only (requires up=1)';
    say($('remote-provider'), ...sidecarText(r.provider));
    say($('remote-tunnel'), ...tunnelText(r));
    feedback('remote-start-error', r.active === false
      ? `${r.start_error || 'The saved route services are not running.'} Find the supervisor log for details.` : '');
    $('remote-check').disabled = r.active === false;
    $('remote-clear').dataset.routeIdentity = identity || '';
  }
  $('remote-current').hidden = !r || editingRoute;
  $('remote-form').hidden = !online || (!!r && !editingRoute);
  $('remote-cancel').hidden = !r;
  $('remote-save').textContent = r ? 'Save public server settings' : 'Enable public server';
  if (!online) {
    remoteMsgAuto = true;
    const msg = hostingState === 'loading' ? 'Checking background services…'
      : hostingState === 'auth_required' ? 'Sign in with your web session token to configure public access.'
      : hostingState === 'auth_rejected' ? 'Your session token was rejected. Sign in again to configure public access.'
      : hostingState === 'unreachable' ? 'Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.'
      : 'Start background services in Overview to configure public access.';
    feedback('remote-msg', msg, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'bad' : '');
  } else if (remoteMsgAuto) {
    remoteMsgAuto = false;
    feedback('remote-msg', '');
  }
}
function routeIdentityKnown(r) { return !!r && Number(r.route_revision) > 0 && !!r.supervisor_instance && Number(hosting?.supervisor_pid) > 0; }
function routeIdentity(r, status = hosting) {
  return { supervisor_pid: Number(status?.supervisor_pid || 0), supervisor_instance: r?.supervisor_instance || '', route_revision: Number(r?.route_revision || 0) };
}
function sameRouteIdentity(a, b) {
  return !!a && !!b && a.supervisor_pid === b.supervisor_pid && a.supervisor_instance === b.supervisor_instance && a.route_revision === b.route_revision;
}
for (const radio of document.querySelectorAll('input[name="route"]')) radio.addEventListener('change', showRouteFields);
$('tuns-user').addEventListener('input', tunsPreview);
$('tuns-name').addEventListener('input', tunsPreview);
$('remote-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  if (pendingActions.size > 0 || kupBusy || pairingRetirementBusy || !hosting) return;
  const kind = routeKind();
  if (!kind) return;
  const wasConfigured = !!hosting?.remote;
  const route = { kind };
  let cloudflareToken = null;
  if (kind === 'tuns') { route.user = $('tuns-user').value; route.name = $('tuns-name').value; }
  if (kind === 'cloudflare') { route.hostname = $('cf-host').value; cloudflareToken = $('cf-token').value || null; }
  if (kind === 'funnel') route.hostname = $('funnel-host').value;
  if (kind === 'url') route.url = $('url-value').value;
  const endpointPolicy = $('allow-external').checked ? 'allow_external' : 'self_hosted_only';
  if (!(await retirePairingBeforeRouteMutation())) return;
  pendingActions.add('route');
  remoteCheckSeq++;
  hostingStateEpoch++;
  $('remote-save').setAttribute('aria-busy', 'true');
  syncHostControls();
  remoteMsgAuto = false;
  feedback('remote-msg', 'Saving public access settings… Other service changes are temporarily unavailable until this finishes.');
  try {
    const st = await invoke('set_route', { route, cloudflareToken, endpointPolicy });
    $('cf-token').value = '';
    editingRoute = false;
    hostingState = 'running';
    showHosting(st);
    feedback('remote-msg', wasConfigured
      ? 'Settings saved. Check the public URL. If it changed, update ntfy on your phone.'
      : 'Public server enabled. Check the public URL before setting up ntfy on your phone.', 'ok');
    if (view === 'setup' && !$('setup-recovery').hidden) $('setup-recovery').focus();
    else $(view === 'setup' ? 'setup-pushes-title' : 'remote-title').focus();
  } catch (e) {
    feedback('remote-msg', `Could not save public access settings: ${errorDetail(e)}`, 'bad');
  } finally {
    $('remote-save').removeAttribute('aria-busy');
    pendingActions.delete('route');
    hostingStateEpoch++;
    syncHostControls();
    void refreshHosting({ force: true });
  }
});
$('remote-check').addEventListener('click', async ({ currentTarget }) => {
  if (!routeIdentityKnown(hosting?.remote)) {
    feedback('remote-check-msg', 'This supervisor does not report a current route identity. Refresh the page or restart Pack, then retry the check.', 'bad');
    return;
  }
  currentTarget.disabled = true;
  const url = shownRemoteUrl;
  const sequence = ++remoteCheckSeq;
  const measuredIdentity = routeIdentity(hosting.remote);
  feedback('remote-check-msg', 'Checking the route health response and anonymous subscription response…');
  try {
    const check = await invoke('check_route');
    const identityMatches = sameRouteIdentity(check.route_identity, measuredIdentity) && sameRouteIdentity(routeIdentity(hosting?.remote), measuredIdentity);
    if (sequence === remoteCheckSeq && url === shownRemoteUrl && identityMatches && !check.superseded) {
      feedback('remote-check-msg', `${check.detail} Phone delivery is separate; use Test my push in Collie IM.`, check.reachable && check.subscribers_need_token ? 'ok' : 'bad');
    } else if (sequence === remoteCheckSeq) feedback('remote-check-msg', 'The route changed while this check was running. Check the current route again.', 'bad');
  } catch (e) {
    if (sequence === remoteCheckSeq && url === shownRemoteUrl) {
      feedback('remote-check-msg', `Could not complete the external check: ${errorDetail(e)}`, 'bad');
    }
  } finally { currentTarget.disabled = hosting?.remote?.active === false || !routeIdentityKnown(hosting?.remote); }
});
$('remote-change').addEventListener('click', () => {
  const config = hosting?.remote;
  if (!config) return;
  const route = config.route;
  document.querySelector(`input[name="route"][value="${route.kind}"]`).checked = true;
  $('allow-external').checked = config.endpoint_policy === 'allow_external';
  if (route.kind === 'tuns') { $('tuns-user').value = route.user; $('tuns-name').value = route.name; }
  if (route.kind === 'cloudflare') { $('cf-host').value = route.hostname; $('cf-token').value = ''; }
  if (route.kind === 'funnel') $('funnel-host').value = route.hostname;
  if (route.kind === 'url') $('url-value').value = route.url;
  editingRoute = true;
  remoteMsgAuto = false;
  hidePassword();
  feedback('remote-msg', '');
  showRemote(config, true);
  showRouteFields();
  document.querySelector('input[name="route"]:checked').focus();
});
$('remote-cancel').addEventListener('click', () => {
  editingRoute = false;
  $('cf-token').value = '';
  remoteMsgAuto = false;
  feedback('remote-msg', '');
  showRemote(hosting?.remote, !!hosting);
  $('remote-change').focus();
});
$('remote-clear').addEventListener('click', async ({ currentTarget }) => {
  if (!hosting?.remote || pendingActions.size > 0 || kupBusy || pairingRetirementBusy) return;
  const remote = hosting.remote;
  if (!routeIdentityKnown(remote)) {
    feedback('remote-msg', 'Pack cannot confirm the current route identity. Refresh the page or restart Pack before turning off this route; no change was sent.', 'bad');
    return;
  }
  const identityAtConfirm = routeIdentity(remote);
  const routeKindAtConfirm = remote.route.kind;
  let paragraph;
  if (routeKindAtConfirm === 'cloudflare') {
    paragraph = 'This stops Pack’s public push server and Cloudflare tunnel, and deletes the saved Cloudflare tunnel token. Pack keeps your subscriber password so you can re-enable public access later.';
  } else if (routeKindAtConfirm === 'tuns') {
    paragraph = 'This stops Pack’s public push server and tuns.sh tunnel. Pack keeps its SSH key and your subscriber password so you can re-enable public access later.';
  } else {
    paragraph = 'This stops Pack’s public push server on this computer (port 18081) and forgets this route. Pack keeps your subscriber password. Stop or change your external tunnel or proxy separately.';
  }
  const impact = remote.endpoint_policy === 'self_hosted_only'
    ? `CollieSocket will restart using its default allowed push servers. Phones using ${remote.public_url} in ntfy will stop receiving push notifications until switched to another reachable push server.`
    : `Phones using ${remote.public_url} in ntfy will stop receiving push notifications until switched to another reachable push server.`;
  const confirmed = await confirmAction({
    title: 'Turn off public push server?', confirmLabel: 'Turn off public server', trigger: currentTarget,
    paragraphs: [paragraph,
      `Saved route identity: supervisor ${identityAtConfirm.supervisor_pid}, instance ${identityAtConfirm.supervisor_instance || 'unavailable'}, revision ${identityAtConfirm.route_revision || 'unavailable'}.`,
      impact
    ],
    guard: () => routeIdentityKnown(hosting?.remote) && sameRouteIdentity(routeIdentity(hosting?.remote), identityAtConfirm) && !!hosting?.remote && hosting.remote.public_url === remote.public_url
      && hosting.remote.route.kind === routeKindAtConfirm && hosting.remote.endpoint_policy === remote.endpoint_policy,
  });
  if (!confirmed) return;
  remoteCheckSeq++;
  const current = await refreshHosting({ force: true });
  const currentRemote = hosting?.remote;
  if (current !== 'ok' || !currentRemote || !sameRouteIdentity(routeIdentity(currentRemote), identityAtConfirm) || currentRemote.public_url !== remote.public_url
    || currentRemote.route.kind !== routeKindAtConfirm || currentRemote.endpoint_policy !== remote.endpoint_policy) {
    feedback('remote-msg', current === 'ok'
      ? 'Public server settings changed while the question was open. Review the current server before turning it off; no change was sent.'
      : 'Pack could not confirm the current public server settings. No change was sent; check the status and try again.', 'bad');
    if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
    return;
  }
  if (!(await retirePairingBeforeRouteMutation())) return;
  remoteMsgAuto = false;
  const ok = await hostAction('route', currentTarget, 'remote-msg', 'clear_route', { expectedIdentity: identityAtConfirm }, {
    pending: 'Turning off public push server…',
    failurePrefix: 'Could not turn off the public push server',
    failureAfterRefresh: true
  });
  if (ok) {
    $('allow-external').checked = false;
    const success = routeKindAtConfirm === 'cloudflare'
      ? 'Public server turned off and saved Cloudflare token deleted. If your phone used this server, choose another reachable server in ntfy.'
      : routeKindAtConfirm === 'tuns'
        ? 'Public server turned off. If your phone used this server, choose another reachable server in ntfy.'
        : 'Public server turned off. If your phone used this server, choose another reachable server in ntfy, and manage your external tunnel or proxy separately.';
    feedback('remote-msg', success, 'ok');
    if (view === 'setup' && !$('setup-recovery').hidden) $('setup-recovery').focus();
    else $(view === 'setup' ? 'setup-pushes-title' : 'remote-title').focus();
  } else if (!currentTarget.hidden && !currentTarget.disabled) {
    currentTarget.focus();
  }
});

function hidePassword() {
  passwordRequest++;
  passwordVisible = false;
  $('phone-password').textContent = '••••••';
  $('phone-password-show').textContent = 'Show';
  $('phone-password-show').setAttribute('aria-label', 'Show subscriber password');
  $('setup-ntfy-password').textContent = '••••••';
  $('setup-password-show').textContent = 'Show';
  $('setup-password-show').setAttribute('aria-label', 'Show subscriber password');
}
async function togglePhonePassword(currentTarget) {
  if (passwordVisible) { hidePassword(); return; }
  const request = ++passwordRequest;
  try {
    const login = await invoke('phone_login');
    const activeContext = view === 'remote' || (view === 'setup' && setupStep === 'ntfy');
    if (login && request === passwordRequest && activeContext && hosting?.remote?.provider.responding
      && hosting?.remote?.active !== false && (desktopTransport || !!webToken)) {
      passwordVisible = true;
      $('phone-password').textContent = login.password;
      $('setup-ntfy-password').textContent = login.password;
      currentTarget.textContent = 'Hide';
      currentTarget.setAttribute('aria-label', 'Hide subscriber password');
    }
  } catch (e) {
    remoteMsgAuto = false;
    feedback(view === 'setup' ? 'setup-ntfy-msg' : 'remote-msg', `Could not read the subscriber password: ${errorDetail(e)}`, 'bad');
  }
}
$('phone-password-show').addEventListener('click', ({ currentTarget }) => togglePhonePassword(currentTarget));
$('setup-password-show').addEventListener('click', ({ currentTarget }) => togglePhonePassword(currentTarget));
$('setup-external-url').addEventListener('input', renderSetup);
for (const radio of document.querySelectorAll('input[name="setup-provider"]')) {
  radio.addEventListener('change', () => {
    if (!radio.checked) return;
    setupProviderChoice = radio.value;
    renderSetup();
  });
}
$('setup-back').addEventListener('click', () => setupGo(['pushes', 'ntfy', 'pair', 'test'][Math.max(0, ['pushes', 'ntfy', 'pair', 'test'].indexOf(setupStep) - 1)]));
$('setup-next').addEventListener('click', () => {
  if ($('setup-next').disabled) return;
  const next = { pushes: 'ntfy', ntfy: 'pair', pair: 'test' }[setupStep];
  if (next) setupGo(next);
});
$('setup-copy-url').addEventListener('click', async () => {
  const value = $('setup-ntfy-url').textContent;
  try { await navigator.clipboard.writeText(value); feedback('setup-ntfy-msg', 'Server URL copied.', 'ok'); }
  catch { feedback('setup-ntfy-msg', 'Copy is unavailable. Select and copy the server URL shown above.'); }
});
$('setup-retry').addEventListener('click', async ({ currentTarget }) => {
  currentTarget.disabled = true;
  await refreshHosting({ force: true });
  currentTarget.disabled = false;
  renderSetup();
  currentTarget.focus();
});
$('setup-sign-in').addEventListener('click', () => {
  if (!desktopTransport) { webSignIn.click(); return; }
  $('setup-recovery').focus();
});

let pairingSession = null;
// The request ID of a pairing_create still running, so leaving the page can cancel it.
let pairingCreating = null;
function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, '0')).join('');
}
let pairingRequestBytes = null;
let pairingPoll = false;
let pairingBusy = false;

// What this page has already shown from the Signal listener of the current QR.
let pairingSignal = null;
let pairingFinishWaits = 0;
function drawPairingQr(size, path, svg = $('pair-qr')) {
  const quiet = 4;
  svg.setAttribute('viewBox', `${-quiet} ${-quiet} ${size + quiet * 2} ${size + quiet * 2}`);
  const shape = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  shape.setAttribute('d', path);
  shape.setAttribute('fill', '#000');
  svg.replaceChildren(shape);
}
$('use-molly').addEventListener('click', () => { $('molly-panel').open = true; });

const mirror = $('mirror-dialog');
let mirrorSession;
function stopMirror() {
  const session = mirrorSession;
  mirrorSession = null;
  clearTimeout(session?.timer);
  if (session?.id) void invoke('mirror_stop', {id: session.id}).catch(() => {});
  $('mirror-qr').replaceChildren();
  $('mirror-box').hidden = true;
  $('mirror-status').textContent = '';
}
function closeMirror() {
  stopMirror();
  mirror.close();
}
mirror.addEventListener('cancel', stopMirror);
$('mirror-close').addEventListener('click', closeMirror);
window.addEventListener('pagehide', closeMirror);
window.addEventListener('hashchange', closeMirror);

async function prepareMirror(message = '') {
  stopMirror();
  const session = mirrorSession = {};
  $('mirror-setup').hidden = false;
  $('mirror-start').hidden = false;
  $('mirror-start').disabled = true;
  $('mirror-choice').hidden = true;
  $('mirror-status').textContent = message;
  const select = $('mirror-host');
  select.replaceChildren();
  try {
    const hosts = await invoke('mirror_hosts');
    if (session !== mirrorSession) return;
    if (!hosts.length) throw new Error();
    for (const [host, name] of hosts) select.add(new Option(name + ' · ' + host, host));
    $('mirror-choice').hidden = hosts.length === 1;
    $('mirror-start').disabled = false;
  } catch {
    if (session === mirrorSession) $('mirror-status').textContent = 'No private network found. Connect to Wi-Fi, then close and reopen this window.';
  }
}
$('enroll').addEventListener('click', event => {
  if (!desktopTransport || !event.target.closest('.mirror-open')) return;
  clearMolly();
  mirror.showModal();
  void prepareMirror();
});

$('mirror-start').addEventListener('click', async () => {
  const session = mirrorSession;
  $('mirror-start').disabled = true;
  try {
    const offer = await invoke('mirror_start', {host: $('mirror-host').value});
    if (session !== mirrorSession) return void invoke('mirror_stop', {id: offer.id}).catch(() => {});
    session.id = offer.id;
    session.until = performance.now() + offer.seconds * 1000;
    $('mirror-setup').hidden = true;
    $('mirror-start').hidden = true;
    $('mirror-status').textContent = 'Scan with Collie IM to send its linking QR to this computer.';
    $('mirror-qr').setAttribute('aria-label', 'Scan with Collie IM');
    drawPairingQr(offer.qr.size, offer.qr.path, $('mirror-qr'));
    $('mirror-box').hidden = false;
    await pollMirror(session);
  } catch {
    if (session === mirrorSession) void prepareMirror('Couldn’t open a private connection. Check your network and try again.');
  }
});

async function pollMirror(session) {
  const seconds = Math.ceil((session.until - performance.now()) / 1000);
  if (seconds <= 0 && !session.id) return prepareMirror('The code expired. Start again for a new code.');
  $('mirror-time').textContent = Math.max(0, seconds) + 's';
  if (seconds <= 0) $('mirror-box').hidden = true;
  if (session.id) {
    try {
      const pollStarted = performance.now();
      const qr = await invoke('mirror_poll', {id: session.id});
      if (session !== mirrorSession) return;
      if (qr) {
        session.id = null;
        // Subtract the whole round trip so IPC delay cannot extend the display.
        session.until = pollStarted + Math.min(40_000, qr.remaining_ms);
        const remaining = Math.ceil((session.until - performance.now()) / 1000);
        if (!(remaining > 0)) return prepareMirror('The code expired. Start again for a new code.');
        $('mirror-box').hidden = false;
        $('mirror-time').textContent = remaining + 's';
        $('mirror-status').textContent = 'Check that Collie shows ' + qr.check + '. If it matches, open Linked devices in Molly or Signal and scan below. Then return to Collie to finish.';
        $('mirror-qr').setAttribute('aria-label', 'Scan with your primary app');
        drawPairingQr(qr.size, qr.path, $('mirror-qr'));
      }
    } catch {
      if (session === mirrorSession) void prepareMirror('Connection closed. Start again for a new code.');
      return;
    }
  }
  session.timer = setTimeout(() => pollMirror(session), session.id ? 400 : Math.min(400, session.until - performance.now()));
}

let mollyQrRequest = 0;
function clearMolly() {
  mollyQrRequest++;
  $('molly-input').value = '';
  $('molly-qr').replaceChildren();
  $('molly-box').hidden = true;
  $('molly-qr-show').textContent = 'Show Molly QR';
}
function mollyStatusText(status) {
  if (!status?.molly_origin) return 'Molly notifications off';
  if (status.molly_incomplete) return 'Some Molly registrations are outside the saved settings. Check the server, then turn off and resume Molly notifications without importing again.';
  if (!status.relay_enabled) return 'Molly settings saved. Resume CollieSocket to receive notifications.';
  if (!status.colliesocket?.responding) return 'Molly settings saved. Waiting for CollieSocket.';
  return 'Molly notifications on · ' + status.molly_origin;
}
function syncMolly(busy) {
  if (!desktopTransport) return;
  const active = hosting?.molly_origin;
  const primary = hosting?.devices?.find(d => d.mode === 'molly_primary');
  const fixed = hosting?.remote?.endpoint_policy === 'self_hosted_only' ? hosting.remote.public_url : active;
  const origin = $('molly-origin');
  if (fixed) origin.value = fixed;
  else if (!origin.value) origin.value = primary?.endpoint_origin || hosting?.remote?.public_url || '';
  origin.readOnly = !!fixed;
  $('molly-state').textContent = mollyStatusText(hosting);
  $('molly-toggle').hidden = !active && !primary;
  $('molly-toggle').textContent = active ? 'Turn off Molly notifications' : 'Resume Molly notifications';
  $('molly-toggle').disabled = busy || (!active && !origin.value.trim());
  $('molly-qr-show').disabled = busy;
  $('molly-import').disabled = busy || !origin.value.trim() || !$('molly-input').value.trim();
  $('molly-input').disabled = busy;
}
$('molly-panel').addEventListener('toggle', () => { if (!$('molly-panel').open) clearMolly(); });
window.addEventListener('hashchange', clearMolly);
window.addEventListener('pagehide', clearMolly);
for (const id of ['molly-input', 'molly-origin']) $(id).addEventListener('input', updatePairingControls);
$('molly-qr-show').addEventListener('click', async () => {
  if (!desktopTransport || !$('molly-box').hidden) return clearMolly();
  const request = ++mollyQrRequest;
  const current = () => request === mollyQrRequest && view === 'enroll' && $('molly-panel').open;
  try {
    const qr = await invoke('molly_link');
    if (!current()) return;
    drawPairingQr(qr.size, qr.path, $('molly-qr'));
    $('molly-box').hidden = false;
    $('molly-qr-show').textContent = 'Hide Molly QR';
    feedback('molly-message', '');
  } catch { if (current()) feedback('molly-message', 'Couldn’t create the Molly QR code. Check that CollieSocket is running.', 'bad'); }
});
async function saveMolly(trigger, importing) {
  if (!desktopTransport || trigger.disabled) return;
  const origin = !importing && hosting.molly_origin ? null : $('molly-origin').value.trim();
  const parameters = importing ? $('molly-input').value.trim() : null;
  $('molly-input').value = '';
  updatePairingControls();
  const account = parameters?.split(' ')[2];
  if (importing && (!/^connection add [a-f0-9-]{36} [0-9]+ [^ ]+ https:\/\/[^ ]+$/.test(parameters))) {
    feedback('molly-message', 'Paste the complete connection add line from Molly.', 'bad');
    return;
  }
  if (origin && !/^https:\/\/[a-z0-9.-]+(:[0-9]+)?\/?$/.test(origin)) {
    feedback('molly-message', 'Enter the HTTPS server URL without a topic, password or query.', 'bad');
    return;
  }
  const replace = importing && (hosting.devices || []).some(d => d.mode === 'molly_primary' && d.account_id === account);
  const title = replace ? 'Replace Molly registration?' : origin ? 'Enable Molly notifications?' : 'Turn off Molly notifications?';
  const paragraphs = origin ? [
    (account ? 'Account ending in ' + account.slice(-8) + '. ' : '') + 'Molly will receive unencrypted notifications without message text through ' + origin + '. Only current accounts and this server will be allowed.',
    replace ? 'Linked Collie devices on this account will stop receiving notifications. Pair them again after replacing Molly.' : 'Collie notifications stay encrypted.'
  ] : ['CollieSocket will stop sending notifications to Molly. Linked Collie devices will still receive encrypted notifications.'];
  const fingerprint = routeFingerprint();
  if (!await confirmAction({title, paragraphs, trigger, confirmLabel: replace ? 'Replace registration' : origin ? 'Enable notifications' : 'Turn off notifications',
    guard: () => view === 'enroll' && !!hosting && routeFingerprint() === fingerprint && !pairingSession && !pendingActions.size})) return;
  pendingActions.add('molly');
  hostingStateEpoch++;
  syncHostControls();
  feedback('molly-message', 'Saving Molly settings…');
  try {
    const result = await invoke('set_molly', {origin, parameters, replace});
    clearMolly();
    showHosting(result.status);
    feedback('molly-message', result.provider_accepted === false ? 'Registered, but the server did not accept the test notification. Check your push server.'
      : '', result.provider_accepted === false ? 'bad' : 'ok');
  } catch (error) {
    feedback('molly-message', typeof error === 'string' ? error : 'Check Accounts & devices and try again.', 'bad');
  } finally {
    pendingActions.delete('molly');
    hostingStateEpoch++;
    syncHostControls();
    void refreshHosting({ force: true });
  }
}
$('molly-import').addEventListener('click', e => saveMolly(e.currentTarget, true));
$('molly-toggle').addEventListener('click', e => saveMolly(e.currentTarget, false));

function updatePairingControls() {
  const remote = hosting?.remote;
  const canUseExternal = !remote || remote.endpoint_policy === 'allow_external';
  const managedPushReady = remote?.provider.responding === true;
  const text = hostingState === 'loading' ? 'Checking background services…'
    : hostingState === 'auth_required' ? 'Sign in with your web session token to pair a phone.'
    : hostingState === 'auth_rejected' ? 'Your session token was rejected. Sign in again to pair a phone.'
    : hostingState === 'unreachable' ? 'Could not reach the Collie Pack web server. Check that collie-pack-headless web is running.'
    : !hosting ? 'Start background services in Overview to pair a phone.'
    : !canUseExternal && !managedPushReady ? 'Waiting for Pack’s public push server to become ready. Check Collie Whistle & public access before pairing.'
    : hosting.molly_origin && !selectedAccount ? 'To add a new Collie account, turn off Molly notifications first in Accounts & devices. You can resume them after pairing.'
    : hosting.molly_origin ? 'Use ' + hosting.molly_origin + ' in your distributor.'
    : !canUseExternal ? 'Configure ntfy or Collie Fetch on your phone with Pack’s server below, then pair.'
    : managedPushReady ? 'Use Pack’s push server below (with ntfy or Collie Fetch) or any UnifiedPush distributor (ntfy, Sunup, Cheogram, Collie Fetch) on your phone.'
    : 'Install a UnifiedPush distributor on your phone (such as ntfy, Sunup, Cheogram, or Collie Fetch), then pair below. No tunnel is required.';
  say($('pair-readiness'), text, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'bad' : '');
  $('pair-provider-setup').hidden = !managedPushReady;
  $('pair-push-origin').textContent = managedPushReady ? remote.public_url : '';
  const linked = !!selectedAccount;
  const eligible = linked ? !!eligibleAccounts(hosting).get(selectedAccount) : !hosting?.molly_origin;
  const label = accountLabels(hosting?.devices || []).get(selectedAccount);
  $('collie-link-help').hidden = !linked || !eligible;
  $('pair-intro').textContent = linked
    ? eligible ? `Keep your primary app. After linking Collie IM to ${label}, scan this computer’s QR in Collie to enable encrypted notifications.`
      : 'CollieSocket couldn’t verify this pairing. Go back to Accounts & devices and check the account.'
    : 'Scan with your primary phone. This links CollieSocket on this computer to your Signal account as a device. Only pair a computer you trust.';
  const sameTarget = pairingAccount === selectedAccount;
  if (!sameTarget && pairingSession) {
    $('pair-other').textContent = $('pair-msg').classList.contains('bad')
      ? $('pair-msg').textContent
      : 'A QR for a different pairing is still open. Creating a code here will cancel that QR.';
  }
  $('pair-feedback').hidden = !sameTarget;
  $('pair-other').hidden = sameTarget || !pairingSession;
  const renew = sameTarget && pairingSession;
  $('pair-new').textContent = linked ? (renew ? 'New linked-device QR' : 'Show linked-device QR')
    : (renew ? 'New account QR' : 'Show account QR');
  const serviceWritePending = pendingActions.size > 0 || kupBusy || hostingStatusUncertain || pairingRetirementBusy;
  syncMolly(pairingBusy || serviceWritePending || !!pairingSession || !hosting);
  $('pair-new').disabled = pairingBusy || serviceWritePending || !eligible || !hosting || (!canUseExternal && !managedPushReady);
  $('pair-submit').disabled = pairingBusy || serviceWritePending || !pairingSession || !pairingRequestBytes?.length;
  $('pair-request').disabled = pairingBusy || serviceWritePending || !pairingSession;
  $('pair-copy').disabled = pairingBusy || serviceWritePending || !eligible || !sameTarget;
  $('pair-cancel').hidden = !pairingSession;
  $('pair-cancel').disabled = pairingBusy || serviceWritePending;
}
// Only the clipboard uses this representation. Keep the original JSON for QR
// rendering and compare it byte-for-byte with fresh status before encoding.
function clipboardOffer(payload) {
  const transport = JSON.parse(payload);
  if (transport.collie_pairing_transport !== 2) return payload;
  const {offer, signal_provisioning_uuid: address, bridge_device_id: device, submit_url: submit} = transport;
  const linked = offer.intent === 'add_receiver';
  const origin = offer.provider_origin;
  const invalid = () => { throw new Error('Invalid pairing offer'); };
  if (offer.pairing_version !== 1 || (!linked && offer.intent !== 'pair_bridge') ||
      !Number.isSafeInteger(offer.expires_at) || offer.expires_at < 1 ||
      !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(offer.session_id)) invalid();

  const base64url = bytes => btoa(String.fromCharCode(...bytes)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');
  function key(value, length) {
    const bytes = Uint8Array.from(atob(value.replaceAll('-', '+').replaceAll('_', '/')), c => c.charCodeAt(0));
    if (bytes.length !== length || base64url(bytes) !== value) invalid();
    return bytes;
  }
  const header = new Uint8Array(123);
  const view = new DataView(header.buffer);
  header[0] = 2;
  header[1] = (linked ? 1 : 0) | (origin !== undefined ? 2 : 0) | (submit !== undefined ? 4 : 0);
  header.set(offer.session_id.replaceAll('-', '').match(/../g).map(hex => parseInt(hex, 16)), 2);
  view.setBigUint64(18, BigInt(offer.expires_at));
  header.set(key(offer.vapid_public_key, 65), 26);
  if (header[26] !== 4) invalid();
  header.set(key(offer.server_public_key, 32), 91);

  const bytes = [...header];
  function field(text, wide = false) {
    if (typeof text !== 'string') invalid();
    const encoded = new TextEncoder().encode(text);
    if (!encoded.length || encoded.length > (wide ? 2048 : 64)) invalid();
    if (wide) bytes.push(encoded.length >> 8);
    bytes.push(encoded.length & 255, ...encoded);
  }
  if (linked) {
    if (transport.signal_bridge_submit !== true || address !== undefined || submit !== undefined ||
        !Number.isInteger(device) || device < 2 || device > 0x7fffffff) invalid();
    const route = new DataView(new ArrayBuffer(4));
    route.setUint32(0, device);
    bytes.push(...new Uint8Array(route.buffer));
  } else {
    if (device !== undefined || transport.signal_bridge_submit !== undefined ||
        typeof address !== 'string' || !/^[A-Za-z0-9_=-]{1,64}$/.test(address)) invalid();
    field(address);
  }
  field(offer.host_label);
  if (origin !== undefined) field(origin, true);
  if (submit !== undefined) field(submit, true);
  const compact = 'collie-pair-2:' + base64url(bytes);
  if (compact.length > 4096) invalid();
  return compact;
}

let pairingPayload = null;
function setPairingPayload(payload) {
  if (pairingSignal) pairingSignal.pendingCopy = null;
  pairingPayload = payload;
  $('pair-copy').hidden = !payload;
  feedback('pair-copy-status', '');
}
$('pair-copy').addEventListener('click', async ({ currentTarget }) => {
  const session = pairingSession;
  const payload = pairingPayload;
  const current = () => payload && payload === pairingPayload && session === pairingSession &&
    session.expires_at * 1000 > Date.now() && !currentTarget.disabled && currentTarget.getClientRects().length > 0;
  if (!current()) return;
  const accepted = await confirmAction({
    title: 'Copy pairing offer?', trigger: currentTarget, confirmLabel: 'Copy offer', guard: current,
    paragraphs: ['Paste only into Collie IM’s UnifiedPush setup on a device you trust. Anyone with this offer can try to pair before it expires.',
      'Clipboard history and synced devices may keep a copy.']
  });
  if (!accepted || !current()) return;
  let verified = false;
  async function checkedOffer() {
    const status = await invoke('pairing_status', {sessionId: session.session_id});
    if (!current() || status.session_id !== session.session_id || status.state !== 'active' ||
        !(status.expires_at * 1000 > Date.now()) ||
        ((status.signal || pairingSignal?.offer_seq) && status.signal?.payload_json !== payload)) {
      throw new Error('Offer changed');
    }
    const copy = clipboardOffer(payload);
    verified = true;
    return copy;
  }
  try {
    // WebKit requires the write call itself to stay inside the confirmation gesture.
    if (navigator.clipboard.write && window.ClipboardItem) {
      const data = checkedOffer().then(text => new Blob([text], {type: 'text/plain'}));
      await navigator.clipboard.write([new ClipboardItem({'text/plain': data})]);
    } else {
      await navigator.clipboard.writeText(await checkedOffer());
    }
    if (current()) feedback('pair-copy-status', 'Offer copied. Paste it in Collie IM, then clear your clipboard.', 'ok');
  } catch {
    if (current()) feedback('pair-copy-status', verified ? 'Couldn’t copy the offer. Allow clipboard access or scan the QR code.' : 'Couldn’t verify this offer. Check the current QR and try again.', 'bad');
  }
});
function retirePairing() {
  setPairingPayload(null);
  pairingSession = null;
  pairingSignal = null;
  pairingRequestBytes = null;
  $('pair-request').value = '';
  $('pair-fallback').open = false;
  $('pair-fallback').hidden = true;
  $('pair-qr').replaceChildren();
  $('pair-box').hidden = true;
  $('pair-route-help').hidden = true;
  pairingBoundRouteFingerprint = null;
}
function pairingErrorText(error, fallback) {
  const code = typeof error === 'string' ? error : error?.message;
  if (pairingAccount && ['invalid_enrollment', 'account_mismatch', 'wrong_account'].includes(code)) return linkedAccountAdvice;
  switch (code) {
    case 'The selected Signal account is no longer eligible. Choose an active encrypted account and try again.':
      return code;
    case 'session_expired':
      return 'This QR expired. Create a new QR and scan it in Collie IM.';
    case 'invalid_session':
      return 'This QR is no longer active—it may have been cancelled or replaced. Create a new QR and scan it in Collie IM.';
    case 'session_consumed':
      return 'This QR was already used. Check Accounts & devices before pairing again.';
    case 'input_too_large':
      return 'That text is too large to be a pairing request. Copy only the text from Share pairing request in Collie IM.';
    case 'invalid_endpoint':
      return 'CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan a new QR.';
    case 'capacity_exceeded':
    case 'queue_full':
      return 'CollieSocket could not accept another pairing request right now. Wait a moment and try again with a new QR.';
    case 'state_unavailable':
      return 'CollieSocket was not ready to finish pairing. Check that background services are running, then try again with a new QR.';
    case 'signal_unavailable':
    case 'signal_protocol_error':
      return 'Pack could not reach Signal to receive the pairing request. Create a new QR, or use Share pairing request in Collie IM and paste it here.';
    case 'bridge_unavailable':
      return 'CollieSocket isn’t running, so a linked device can’t send its request through Signal. Start CollieSocket, or use Share pairing request in Collie IM and paste it here.';
    case 'cancelled':
      return 'This QR was cancelled. Create a new QR when you’re ready to pair.';
    case 'not_found':
      return 'Pair your account with CollieSocket before adding a linked device.';
    case 'epoch_conflict':
    case 'idempotency_conflict':
    case 'invalid_enrollment':
    case 'invalid_offer':
    case 'invalid_request':
    case 'invalid_envelope':
    case 'invalid_json':
    case 'invalid_key':
    case 'unsupported_version':
    case 'unsupported_intent':
    case 'capability_required':
    case 'encryption_required':
      return 'CollieSocket rejected this pairing request. Create a new QR, scan it in Collie IM, and try again.';
    default:
      return fallback;
  }
}
function signalUnavailableText(code) {
  return code === 'bridge_unavailable'
    ? 'CollieSocket isn’t running, so the linked device can’t send its request through Signal. Use Share pairing request in Collie IM and paste the request below.'
    : 'Pack could not reach Signal, so Collie IM can’t send the request automatically. Use Share pairing request in Collie IM and paste the request below.';
}
const linkedAccountAdvice = 'Check that this device is linked to the selected Signal account. For a different account, choose Add account and scan with its primary phone.';
function pairingRejectedText(code) {
  if (pairingAccount && ['invalid_enrollment', 'account_mismatch', 'wrong_account'].includes(code)) return linkedAccountAdvice;
  const fix = code === 'invalid_endpoint'
    ? 'CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan the QR again.'
    : code === 'input_too_large' ? 'The request was too large to be a pairing request. Scan the QR again in Collie IM.'
    : code === 'invalid_session' ? 'It was for a different or older QR. Scan the QR shown here in Collie IM.'
    : 'Scan the QR again in Collie IM, or use Share pairing request and paste it below.';
  return `CollieSocket rejected a pairing request that arrived through Signal. This QR is still active. ${fix}`;
}
// Follow the Signal listener: draw each new QR address and report rejections and failures once.
function applyPairingSignal(signal, state) {
  if (!pairingSignal || !signal) return;
  if (signal.offer_seq > pairingSignal.offer_seq && signal.payload_json) {
    pairingSignal.offer_seq = signal.offer_seq;
    setPairingPayload(signal.payload_json);
    drawPairingQr(signal.size, signal.path);
  }
  if (signal.rejected_seq > pairingSignal.rejected_seq) {
    pairingSignal.rejected_seq = signal.rejected_seq;
    feedback('pair-result', pairingRejectedText(signal.rejected), 'bad');
  }
  if (signal.error && !pairingSignal.error) {
    pairingSignal.error = signal.error;
    if (state === 'active' && signal.error !== 'cancelled') {
      $('pair-route-help').textContent = signalUnavailableText(signal.error);
      feedback('pair-msg', 'Signal delivery stopped. This QR still works with Share pairing request until it expires.', 'bad');
    }
  }
}
async function newPairing() {
  if ($('pair-new').disabled) return;
  const selectedAccountId = selectedAccount;
  const intent = selectedAccountId ? 'add_receiver' : 'pair_bridge';
  setupPairingAccepted = false;
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-msg', 'Creating a single-use QR (valid for 5 minutes)…');
  feedback('pair-result', '');
  try {
    if (pairingSession) {
      const cancelled = await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
      // Signal may have delivered the request just before the cancel: show that pairing, not a new QR.
      if (cancelled?.state === 'consumed') { showPaired(cancelled.enrollment); return; }
      retirePairing();
    }
    pairingAccount = selectedAccountId;
    const status = await invoke('supervisor_status');
    if (!status) throw new Error('Background services stopped while preparing the pairing offer.');
    hosting = status;
    hostingState = 'running';
    showHosting(status);
    if (selectedAccountId && !eligibleAccounts(status).get(selectedAccountId)) {
      throw new Error('The selected Signal account is no longer eligible. Choose an active encrypted account and try again.');
    }
    const requestId = newRequestId();
    pairingCreating = requestId;
    const detail = await invoke('pairing_create', {
      hostLabel: hosting.pairing_host_label || 'This Collie Pack',
      ttlSeconds: 300,
      intent,
      accountId: selectedAccountId,
      requestId
    });
    if (pairingCreating === requestId) pairingCreating = null;
    const offer = detail.offer;
    const transport = JSON.parse(detail.payload_json || detail.offer_json);
    pairingSession = offer;
    pairingBoundRouteFingerprint = routeFingerprint(hosting);
    setPairingPayload(detail.payload_json || detail.offer_json);
    drawPairingQr(detail.size, detail.path);
    $('pair-host').textContent = selectedAccountId ? 'Linked device' : 'Primary phone';
    $('pair-provider').textContent = offer.provider_origin ? ` · ${offer.provider_origin}` : '';
    $('pair-box').hidden = false;
    $('pair-route-help').hidden = false;
    const confirmLabel = intent === 'add_receiver' ? 'Add device' : 'Pair';
    feedback('pair-msg', `In Collie IM, open Settings → Notifications → Configure UnifiedPush → CollieSocket or MollySocket. Scan this QR code or choose “Copy pairing offer” below and paste it in Collie IM, then tap ${confirmLabel}. Keep the code private.`, 'ok');
    pairingSignal = { offer_seq: detail.signal?.offer_seq || 0, rejected_seq: detail.signal?.rejected_seq || 0, error: null };
    pairingFinishWaits = 0;
    $('pair-route-help').textContent = detail.transport === 'signal'
      ? 'Collie IM sends the pairing request through Signal, so your phone and this computer don’t need to share a network. If Collie IM can’t send it, use Share pairing request in Collie IM and paste it below.'
      : detail.signal_error ? signalUnavailableText(detail.signal_error)
      : transport.submit_url
        ? 'If Collie IM can’t connect automatically (for example due to a firewall or different network), use Share pairing request in Collie IM and paste it below.'
        : 'Automatic local delivery is unavailable. Use Share pairing request in Collie IM and paste the request below.';
    updatePairingClock();
  } catch (error) {
    feedback('pair-msg', pairingErrorText(error, 'Pack could not confirm whether it created a QR. Check Accounts & devices before creating another offer; an unclaimed QR expires after five minutes.'), 'bad');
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
    setPairingPayload(null);
    pairingRequestBytes = null;
    $('pair-request').value = '';
    $('pair-submit').disabled = true;
    feedback('pair-msg', pairingErrorText('session_expired'), 'bad');
  }
  $('pair-countdown').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}
function showPaired(device, pasted = false, warning) {
  const result = pasted ? 'Pairing request accepted. Check Collie IM on your phone to confirm.'
    : pairingSession?.intent === 'add_receiver' ? 'Linked device paired.' : 'Phone paired.';
  const status = ['encrypted_v3', 'encrypted_v4'].includes(device?.mode)
    ? `${modeText(device)} · ${device.endpoint_origin || 'Push server unverified'}.`
    : 'Device details could not be verified yet—check Accounts & devices.';
  const saveWarning = warning ? 'Pack could not save the pairing status here. Check Accounts & devices.' : '';
  setupPairingAccepted = !pairingAccount && view === 'setup' && setupStep === 'pair';
  if (pairingAccount !== selectedAccount || (view === 'enroll' && $('pair-page').hidden)) {
    feedback('devices-result', [result, status, saveWarning].filter(Boolean).join(' '), 'ok');
  }
  feedback('pair-result', [result, status, saveWarning].filter(Boolean).join(' '), 'ok');
  retirePairing();
  updatePairingControls();
  feedback('pair-msg', '');
  void refreshHosting();
}
async function refreshPairing() {
  if (!pairingSession || pairingBusy || pairingPoll || !(view === 'enroll' || (view === 'setup' && setupStep === 'pair'))) return;
  const session = pairingSession;
  pairingPoll = true;
  try {
    const pending = pairingSignal?.pendingCopy;
    const { state, enrollment: device, signal, session_id, expires_at } = await invoke('pairing_status', { sessionId: session.session_id });
    if (session !== pairingSession || pairingBusy) return;
    applyPairingSignal(signal, state);
    if (state !== 'active') setPairingPayload(null);
    else if (pending && pending === pairingSignal?.pendingCopy && session_id === session.session_id &&
             expires_at * 1000 > Date.now() && session.expires_at * 1000 > Date.now() &&
             ((!signal && !pairingSignal.offer_seq) ||
              (signal?.offer_seq === pairingSignal.offer_seq && signal.payload_json === pending))) {
      setPairingPayload(pending);
    }
    // Give Pack a moment to record a Signal-delivered enrollment before showing the result.
    if (state === 'consumed' && signal && !signal.finished && pairingFinishWaits++ < 5) return;
    if (state === 'consumed') {
      showPaired(device);
    } else if (state && state !== 'active') {
      retirePairing();
      updatePairingControls();
      const failed = signal?.error && !['cancelled', 'session_expired', 'session_consumed'].includes(signal.error) ? signal.error : null;
      const msg = failed ? pairingErrorText(failed, pairingErrorText('invalid_session'))
        : state === 'expired' ? pairingErrorText('session_expired')
        : state === 'cancelled' ? 'This QR was cancelled. Create a new QR when you’re ready to pair.'
        : state === 'superseded' ? 'This QR was replaced by a newer one. Scan the current QR or create a new one.'
        : pairingErrorText('invalid_session');
      feedback('pair-msg', msg, 'bad');
    }
  } catch { /* The active offer remains visible; the next poll can recover. */ }
  finally { pairingPoll = false; }
}
let pairingBoundRouteFingerprint = null;
function routeFingerprint(status = hosting) {
  const route = status?.remote;
  return JSON.stringify([status?.molly_origin || '', route ? [status?.supervisor_pid || 0, route.supervisor_instance || '', route.route_revision || 0,
    route.public_url || '', route.endpoint_policy || ''] : [status?.supervisor_pid || 0, '', 0, '', '']]);
}
async function retirePairingBeforeRouteMutation() {
  if (pairingRetirementBusy) return false;
  if (!pairingSession) return true;
  const session = pairingSession;
  pairingRetirementBusy = true;
  syncHostControls();
  feedback('pair-msg', 'Cancelling the active QR before changing its push server…');
  feedback('remote-msg', 'Cancelling the active QR before changing the push server…');
  try {
    const result = await invoke('pairing_cancel', { sessionId: session.session_id });
    if (result?.state === 'consumed') {
      // A phone paired against the current route just before the cancel: keep that route.
      if (pairingSession === session) showPaired(result.enrollment);
      pairingBoundRouteFingerprint = null;
      feedback('remote-msg', 'A device paired with the active QR just before the push server change, so Pack did not send the change. Check Authorized devices, then change the push server again if needed.', 'bad');
      return false;
    }
    if (pairingSession === session) retirePairing();
    pairingBoundRouteFingerprint = null;
    feedback('pair-msg', 'The active QR was cancelled before the push server change. Create a new QR after the route is ready.');
    feedback('remote-msg', 'The active QR was cancelled before the push server change. Create a new QR after the route is ready.');
    return true;
  } catch (error) {
    const message = `Pack could not confirm that the active QR was cancelled, so the route change was not sent. The QR may still work until it expires. Check Authorized devices and try again. ${errorDetail(error)}`;
    feedback('pair-msg', message, 'bad');
    feedback('remote-msg', message, 'bad');
    return false;
  } finally {
    pairingRetirementBusy = false;
    syncHostControls();
  }
}
async function reconcileStalePairing(session) {
  try {
    const result = await invoke('pairing_status', { sessionId: session.session_id });
    if (result.state === 'active') {
      await invoke('pairing_cancel', { sessionId: session.session_id });
      feedback('pair-msg', 'The saved push server changed in another Pack client. The old QR was cancelled; create a new QR after checking the current route.');
    } else if (result.state === 'consumed') {
      feedback('pair-msg', 'The push server changed while this QR was active. A pairing request may already have completed; check Accounts & devices before pairing again.', 'bad');
    } else {
      feedback('pair-msg', 'The saved push server changed in another Pack client. The old QR is no longer shown; check Accounts & devices before creating another one.');
    }
  } catch (error) {
    feedback('pair-msg', `The saved push server changed in another Pack client. Pack hid the old QR but could not verify its state. Check Accounts & devices before creating another QR. ${errorDetail(error)}`, 'bad');
  }
}
$('pair-new').addEventListener('click', newPairing);
$('pair-cancel').addEventListener('click', async () => {
  if (pairingBusy || !pairingSession) return;
  pairingBusy = true;
  updatePairingControls();
  try {
    const result = await invoke('pairing_cancel', { sessionId: pairingSession.session_id });
    // Signal may have delivered the request just before the cancel: report what really happened.
    if (result?.state === 'consumed') showPaired(result.enrollment);
    else {
      retirePairing();
      feedback('pair-msg', 'Pairing cancelled. This QR can no longer be used.');
    }
  } catch (error) {
    // Only a new status request may restore copying after an uncertain cancel.
    if (pairingSignal && pairingPayload) pairingSignal.pendingCopy = pairingPayload;
    pairingPayload = null;
    $('pair-copy').hidden = true;
    feedback('pair-copy-status', '');
    feedback('pair-msg', pairingErrorText(error, 'Pack could not confirm whether this QR was cancelled. It may remain usable until it expires. Check Accounts & devices before pairing again.'), 'bad');
  }
  finally { pairingBusy = false; updatePairingControls(); }
});
$('pair-request').addEventListener('input', ({ currentTarget }) => {
  pairingRequestBytes = currentTarget.value.length <= 11264 ? new TextEncoder().encode(currentTarget.value) : null;
  if (pairingRequestBytes?.length > 11264) pairingRequestBytes = null;
  feedback('pair-result', currentTarget.value && !pairingRequestBytes
    ? 'That text is too large to be a pairing request. Copy only the text from Share pairing request in Collie IM.' : '', 'bad');
  updatePairingControls();
});
$('pair-submit').addEventListener('click', async () => {
  if ($('pair-submit').disabled) return;
  let sessionId;
  try {
    sessionId = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(pairingRequestBytes))?.session_id;
  } catch {
    feedback('pair-result', 'That does not look like a pairing request from Collie IM. Copy the full text from Share pairing request and paste it here.', 'bad');
    return;
  }
  if (!sessionId) {
    feedback('pair-result', 'That does not look like a pairing request from Collie IM. Copy the full text from Share pairing request and paste it here.', 'bad');
    return;
  }
  if (sessionId !== pairingSession.session_id) {
    feedback('pair-result', 'This request is for a different QR. Scan the current QR in Collie IM and share the request again.', 'bad');
    return;
  }
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-result', 'Checking pairing request with CollieSocket…');
  let bytes = '';
  for (const byte of pairingRequestBytes) bytes += String.fromCharCode(byte);
  try {
    const result = await invoke('pairing_submit', { requestBase64: btoa(bytes) });
    if (typeof result.receipt_json !== 'string') throw new Error('CollieSocket returned no pairing receipt.');
    showPaired(result.enrollment, true, result.warning);
  } catch (error) {
    feedback('pair-result', pairingErrorText(error, 'Pack could not confirm the pairing request outcome. Check Accounts & devices before submitting it again.'), 'bad');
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
  }
  if (kdeDesktop) {
    refreshKup();
    if (!$('bg-ask').disabled) refreshBackground();
  }
}
window.addEventListener('hashchange', tick);
// Closing or leaving the web page cancels its QR, which also stops the Signal listener.
// The desktop window does the same from Rust when it exits.
window.addEventListener('pagehide', () => {
  if (desktopTransport || !webToken) return;
  const cancel = body => fetch('/api/pairing_cancel', {
    method: 'POST', keepalive: true, cache: 'no-store',
    headers: { 'Authorization': `Bearer ${webToken}`, 'Content-Type': 'application/json' },
    body: JSON.stringify(body)
  }).catch(() => {});
  if (pairingSession) cancel({ sessionId: pairingSession.session_id });
  // A QR still being created is cancelled by its request ID; Pack leaves newer QRs alone.
  if (pairingCreating) cancel({ requestId: pairingCreating });
});
showView(false);
tick();
if (desktopTransport) {
  void refreshRecoveryKey();
  void refreshRecoveryReachability();
}
setInterval(tick, 2000);
