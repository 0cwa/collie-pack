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
let hostingState = 'loading'; // 'loading' | 'auth_required' | 'auth_rejected' | 'unreachable' | 'stop_unconfirmed' | 'stopped' | 'running'
const webSignIn = document.getElementById('web-sign-in');
const $ = (id) => document.getElementById(id);
for (const group of Object.values(packText)) {
  for (const key of Object.keys(group)) group[key] = t(group[key].replaceAll('{host}', 'computer'));
}
for (const node of document.querySelectorAll('[data-text]')) {
  const [group, key] = node.dataset.text.split('.');
  node.textContent = packText[group][key];
}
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
    ? t('That session token was rejected. Copy the current token from collie-pack-headless web and try again.') : ''));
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
      feedback('web-auth-error', t('Paste the session token printed by collie-pack-headless web.'), 'bad');
      $('web-token-input').focus();
      return;
    }
    webAuthVerifying = true;
    webAuthRejected = false;
    $('web-auth-submit').disabled = true;
    $('web-token-input').removeAttribute('aria-invalid');
    feedback('web-auth-error', t('Checking session token…'));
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
      openWebAuth(t('That session token was rejected. Copy the current token from collie-pack-headless web and try again.'));
    } else if (result === 'unreachable') {
      setWebToken(null);
      $('web-token-input').value = '';
      feedback('web-auth-error', t('Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.'), 'bad');
      $('web-auth-submit').focus();
    }
  });
}
async function invoke(command, args) {
  if (desktopTransport) return window.__TAURI__.core.invoke(command, args);
  if (!webToken) {
    const err = new Error(t('Sign in with your web session token first.'));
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
    const err = new Error(t('Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.'));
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
      if (!webAuthVerifying) openWebAuth(t('That session token was rejected. Copy the current token from collie-pack-headless web and try again.'));
      const err = new Error(t('That session token was rejected. Copy the current token from collie-pack-headless web and try again.'));
      err.code = 'auth_rejected';
      throw err;
    }
    const err = new Error('Authentication attempt was replaced.'); err.code = 'stale_auth'; throw err;
  }
  if (epoch !== webAuthEpoch) { const err = new Error('Authentication attempt was replaced.'); err.code = 'stale_auth'; throw err; }
  if (!response.ok) {
    const result = await response.json().catch(() => null);
    throw new Error(result?.error || t('Request failed (HTTP {status}).', { status: response.status }));
  }
  return response.json();
}
function errorDetail(error) {
  const text = typeof error === 'string' ? error : error?.message || String(error || '');
  return text.replace(/^Error:\s*/, '').trim();
}

let logsTrigger = null;
let logsPath = '';
async function openLogs(trigger) {
  logsTrigger = trigger;
  const panel = $('logs-panel');
  panel.hidden = false;
  $('logs-title').focus();
  logsPath = '';
  $('logs-path').textContent = t('Loading…');
  $('logs-files').replaceChildren();
  feedback('logs-copy-status', '');
  try {
    const info = await invoke('logs_info');
    logsPath = info.logs_dir;
    $('logs-path').textContent = logsPath;
    const runtime = info.runtime_kind.replace('_', ' ');
    $('logs-context').textContent = info.source === 'supervisor'
      ? t('Path confirmed by the running {runtime} supervisor.', { runtime })
      : t('Expected {runtime} location from this Pack client; the supervisor is stopped or unreachable.', { runtime });
    $('logs-empty').hidden = info.files.some(file => file.exists);
    for (const file of info.files) {
      const item = document.createElement('li');
      item.textContent = `${file.label}: ${file.file_name} — ${file.exists ? t('present') : t('not created yet')}`;
      $('logs-files').append(item);
    }
  } catch (error) {
    $('logs-path').textContent = t('Could not determine the Pack log location.');
    $('logs-context').textContent = errorDetail(error);
    $('logs-empty').hidden = true;
  }
}
for (const id of ['logs-open', 'remote-logs-open']) $(id).addEventListener('click', event => openLogs(event.currentTarget));
$('logs-close').addEventListener('click', () => { $('logs-panel').hidden = true; logsTrigger?.focus(); });
$('logs-copy').addEventListener('click', async () => {
  const path = logsPath;
  if (!path) return;
  let copied = false;
  try { await navigator.clipboard.writeText(path); copied = true; } catch {}
  if (!copied) {
    const input = document.createElement('textarea');
    input.value = path; input.setAttribute('readonly', ''); input.style.position = 'fixed'; input.style.opacity = '0';
    document.body.append(input); input.select();
    try { copied = document.execCommand('copy'); } catch {}
    input.remove();
  }
  feedback('logs-copy-status', copied ? t('Copied the Pack host path.') : t('Copy was unavailable. Select and copy the path shown above.'), copied ? 'ok' : 'bad');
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
let activeKeygenPrompt = null;
let activeLockPrompt = null;
let activeEraseConfirm = null;

function recoveryDeliveryText(state, outcome) {
  if (state === 'acked') {
    return {
      rejected: t('The phone rejected the request.'),
      failed: t('The phone reported a failure.'),
      locked: t('The phone reported that Collie IM was locked.')
    }[outcome] || t('The phone acknowledged the request. Data removal cannot be confirmed.');
  }
  return {
    queued: t('Waiting for delivery through CollieSocket.'),
    accepted_by_provider: t('Accepted by push provider — not proof the device received or ran it'),
    expired: t('Expired before the push provider accepted it.'),
    provider_rejected: t('Rejected by the push provider (HTTP 401/403).'),
    gone: t('Push address is gone (HTTP 404/410) — linked device route marked stale.'),
    cancelled: t('Cancelled on CollieSocket relay. Cancellation is best-effort until the device commits.'),
    failed: t('Delivery failed before provider acceptance.'),
    unknown: t('Unknown command ID — no record in CollieSocket.')
  }[state] || t('Unknown command ID — no record in CollieSocket.');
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

let recoveryRefresh = 0;
let oldPhones = false;
let oldAddress = false;
function showOldRecovery() {
  $('recovery-old').hidden = !oldPhones && !oldAddress;
  $('recovery-disable').hidden = !oldAddress;
}
async function refreshRecoveryReachability() {
  if (!desktopTransport) return;
  const seq = ++recoveryRefresh;
  const list = $('recovery-targets');
  if (!list) return;
  try {
    const targets = await invoke('recovery_targets');
    if (seq !== recoveryRefresh) return;
    list.replaceChildren(...targets.map(recoveryTargetDetails));
    oldPhones = targets.length > 0;
    showOldRecovery();
  } catch {
    if (seq !== recoveryRefresh) return;
    list.textContent = t('Could not check these phones. Reopen Pack to try again.');
    oldPhones = true;
    showOldRecovery();
  }
}

function recoveryTargetDetails(device) {
  const edition = { 'collieim-android': 'Collie IM', 'collieim-android-trailblazer': 'TrailBlazer Beta' }[device.product] || device.product;
  const accessibleName = edition + ' · …' + device.installation_id.slice(-8);
  const details = document.createElement('details');
  details.className = 'device-recovery-details';
  const summary = document.createElement('summary');
  summary.textContent = accessibleName + (device.unlinked ? t(' · Unlinked, erase only') : '') + (device.pending?.length ? t(' · Pending requests') : '');
  const recKey = recoveryDeviceKey(device) + ":" + device.installation_id + ":" + device.enrollment_generation;
  const savedDraft = recoveryDrafts.get(recKey) || {};
  const timed = device.messaging_active === true && !device.unlinked;
  const durable = device.erase_allowed && device.erase_after_unlink_consented && device.reachability === 'armed';
  const draft = {
    deliveryMode: !timed ? 'until_reconnect' : 'bounded_ttl',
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

  const modeLabel = document.createElement('label');
  modeLabel.textContent = t('Delivery mode');
  const modeSelect = document.createElement('select');
  for (const [modeVal, label] of [
    ['bounded_ttl', t('For up to 24 hours')],
    ['until_reconnect', t('Until reconnect (erase only)')]
  ]) {
    if (modeVal === 'bounded_ttl' && !timed) continue;
    if (modeVal === 'until_reconnect' && !durable) continue;
    const opt = document.createElement('option');
    opt.value = modeVal;
    opt.textContent = label;
    modeSelect.append(opt);
  }
  modeSelect.value = draft.deliveryMode;
  modeLabel.append(modeSelect);
  modeLabel.hidden = modeSelect.options.length < 2;

  const ttlLabel = document.createElement('label');
  ttlLabel.textContent = t('Delivery window (up to 24h)');
  const ttlSelect = document.createElement('select');
  for (const [secs, label] of [['3600', t('1 hour')], ['21600', t('6 hours')], ['86400', t('24 hours')]]) {
    const opt = document.createElement('option');
    opt.value = secs;
    opt.textContent = label;
    ttlSelect.append(opt);
  }
  ttlSelect.value = draft.ttlSeconds;
  ttlLabel.append(ttlSelect);

  const modeNote = document.createElement('p');
  modeNote.className = 'note';
  modeNote.textContent = t('CollieSocket keeps the erase request until the phone reconnects or you cancel. Once the phone accepts, cancellation may be too late.');

  fields.append(modeLabel, ttlLabel);

  const actions = document.createElement('div');
  actions.className = 'row';
  const lockBtn = document.createElement('button');
  lockBtn.type = 'button';
  lockBtn.className = 'secondary device-recovery-lock';
  lockBtn.textContent = t('Lock Collie IM');
  lockBtn.hidden = !timed;
  lockBtn.setAttribute('aria-label', t('Lock linked device {name}', { name: accessibleName }));

  const eraseBtn = document.createElement('button');
  eraseBtn.type = 'button';
  eraseBtn.className = 'danger device-recovery-erase';
  eraseBtn.textContent = t('Erase Collie IM data…');
  eraseBtn.hidden = !device.erase_allowed;
  eraseBtn.setAttribute('aria-label', t('Erase linked device {name}', { name: accessibleName }));
  actions.append(lockBtn, eraseBtn);

  const syncModeState = () => {
    const untilReconnect = modeSelect.value === 'until_reconnect';
    ttlSelect.disabled = untilReconnect;
    ttlLabel.hidden = untilReconnect;
    modeNote.hidden = !untilReconnect;
    lockBtn.dataset.modeDisabled = untilReconnect ? '1' : '';
    lockBtn.disabled = untilReconnect || recoveryBusy || pendingActions.size > 0 || kupBusy || hostingStatusUncertain || pairingRetirementBusy;
  };
  const syncDraft = () => {
    draft.deliveryMode = modeSelect.value;
    draft.ttlSeconds = ttlSelect.value;
    recoveryDrafts.set(recKey, draft);
    syncModeState();
  };
  for (const input of [modeSelect, ttlSelect]) {
    input.addEventListener('input', syncDraft);
    input.addEventListener('change', syncDraft);
  }
  syncModeState();

  const msg = document.createElement('p');
  msg.setAttribute('role', 'status');
  msg.hidden = true;

  const statuses = document.createElement('div');
  const boxes = new Map();
  const renderRecoveryStatus = (res, cancelNoteText = '') => {
    let statusBox = boxes.get(res.command_id);
    if (!statusBox) {
      statusBox = document.createElement('div');
      statusBox.className = 'device-recovery-status';
      boxes.set(res.command_id, statusBox);
      statuses.append(statusBox);
    }
    statusBox.replaceChildren();
    const stateLine = document.createElement('p');
    const stateBadge = document.createElement('strong');
    stateBadge.textContent = res.action === 'erase' ? t('Erase') : t('Lock');
    stateLine.append(stateBadge, ' — ', recoveryDeliveryText(res.state, res.ack_outcome));
    const metaLine = document.createElement('p');
    metaLine.className = 'note';
    const parts = [t('Command: {commandId}', { commandId: res.command_id })];
    if (res.delivery_mode) parts.push(t('Mode: {deliveryMode}', { deliveryMode: res.delivery_mode }));
    if (typeof res.expires_at === 'number' && res.expires_at > 0) {
      const utc = new Date(res.expires_at * 1000).toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
      parts.push(t('Expires: {utc}', { utc }));
    } else if (res.delivery_mode === 'until_reconnect') {
      parts.push(t('Expires: until reconnect'));
    }
    if (typeof res.http_status === 'number') parts.push(`HTTP ${res.http_status}`);
    metaLine.textContent = parts.join(' · ');
    const checkRow = document.createElement('p');
    checkRow.className = 'row';
    const checkBtn = document.createElement('button');
    checkBtn.type = 'button';
    checkBtn.className = 'secondary device-recovery-check';
    checkBtn.textContent = t('Refresh delivery status');
    checkBtn.addEventListener('click', async () => {
      if (recoveryBusy) return;
      recoveryBusy = true;
      syncHostControls();
      msg.hidden = true;
      try {
        const updated = await invoke('recovery_status', { commandId: res.command_id });
        const merged = { ...res, ...updated, device_receipt_verified: false };
        renderRecoveryStatus(merged);
      } catch (error) {
        msg.className = 'bad';
        msg.textContent = errorDetail(error) || t('Could not refresh delivery status.');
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
      cancelBtn.textContent = t('Cancel pending command');
      cancelBtn.addEventListener('click', async () => {
        if (recoveryBusy) return;
        recoveryBusy = true;
        syncHostControls();
        msg.hidden = true;
        try {
          const cancelled = await invoke('recovery_cancel', { commandId: res.command_id });
          const note = `${cancelled.warning} (cancelled_on_relay=${cancelled.cancelled_on_relay}, device_cancelled_verified=false).`;
          const next = cancelled.cancelled_on_relay
            ? { ...res, state: 'cancelled', device_receipt_verified: false }
            : res;
          renderRecoveryStatus(next, note);
        } catch (error) {
          msg.className = 'bad';
          msg.textContent = errorDetail(error) || t('Could not cancel recovery command.');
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
  for (const command of device.pending || []) renderRecoveryStatus(command);

  const readValidatedInputs = (forAction) => {
    msg.hidden = true;
    if (!recoveryKeyInfo) {
      msg.className = 'bad';
      msg.textContent = t('Create an owner recovery key above before sending a lock or erase command.');
      msg.hidden = false;
      return null;
    }
    const product = device.product;
    const installationId = device.installation_id;
    const generation = device.enrollment_generation;
    const deliveryMode = modeSelect.value === 'until_reconnect' ? 'until_reconnect' : 'bounded_ttl';
    const ttlSeconds = deliveryMode === 'bounded_ttl' ? Number(ttlSelect.value) : null;
    if (deliveryMode === 'until_reconnect' && forAction !== 'erase') {
      msg.className = 'bad';
      msg.textContent = t('Until-reconnect delivery is only allowed for erase commands (lock requires Bounded TTL).');
      msg.hidden = false;
      return null;
    }
    if (!product || !/^[a-z0-9][a-z0-9._-]{0,63}$/.test(product)) {
      msg.className = 'bad';
      msg.textContent = t('Enter a valid product identifier (for example collieim-android).');
      msg.hidden = false;
      return null;
    }
    if (!isValidUuidV4(installationId)) {
      msg.className = 'bad';
      msg.textContent = t('Enter the valid lowercase UUIDv4 installation ID from Collie IM.');
      msg.hidden = false;
      return null;
    }
    if (!Number.isInteger(generation) || generation < 1) {
      msg.className = 'bad';
      msg.textContent = t('Enrollment generation must be a whole number of 1 or higher.');
      msg.hidden = false;
      return null;
    }
    if (deliveryMode === 'bounded_ttl' && (!Number.isInteger(ttlSeconds) || ttlSeconds < 1 || ttlSeconds > 86400)) {
      msg.className = 'bad';
      msg.textContent = t('Delivery window must be between 1 second and 24 hours.');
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
      title: t('Lock {name}?', { name: accessibleName }),
      trigger: currentTarget,
      paragraphs: [
        t('Product: {product}', { product: params.product }),
        t('Installation ID: {installationId}', { installationId: params.installationId }),
        t('Enrollment generation: {generation}', { generation: params.generation }),
        t('Delivery mode: bounded_ttl · {ttlSeconds}s (up to 24h) · expires {utc} (Unix {expiresAt})', { ttlSeconds: params.ttlSeconds, utc: expiry.utc, expiresAt: expiry.expiresAt }),
        t('CollieSocket will encrypt and forward the signed lock command to the push server. Push server acceptance is not proof that the linked device received or ran it.')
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
      renderRecoveryStatus(res);
    } catch (error) {
      msg.className = 'bad';
      msg.textContent = errorDetail(error) || t('Could not send lock command.');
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
      ? t('Delivery mode: until_reconnect (erase-only; queued until device reconnects or cancelled)')
      : (() => {
        const expiry = formatExpiryPreview(params.ttlSeconds);
        return t('Delivery mode: bounded_ttl · {ttlSeconds}s (up to 24h) · expires {utc} (Unix {expiresAt})', { ttlSeconds: params.ttlSeconds, utc: expiry.utc, expiresAt: expiry.expiresAt });
      })();
    const allowedConfirmations = [params.installationId];
    const expectedHint = params.installationId;
    const unlocked = await confirmRecoveryErase({
      title: t('Erase {name}?', { name: accessibleName }),
      trigger: currentTarget,
      allowedConfirmations,
      expectedHint,
      paragraphs: [
        t('Every local Collie account in this installation will be cleared. Nothing deletes the Signal account, linked peers, external backups, exports, or other apps.'),
        t('Product: {product} · Installation ID: {installationId} · Generation: {generation}', { product: params.product, installationId: params.installationId, generation: params.generation }),
        windowSummary,
        t('Push server acceptance is not proof that the linked device received or erased its data.')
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
      renderRecoveryStatus(res);
    } catch (error) {
      msg.className = 'bad';
      msg.textContent = errorDetail(error) || t('Could not send erase command.');
      msg.hidden = false;
    } finally {
      recoveryBusy = false;
      syncHostControls();
    }
  });

  const ready = device.reachability === 'armed';
  const unavailable = !timed && !durable;
  fields.hidden = actions.hidden = unavailable;
  if (unavailable) modeNote.hidden = true;
  const note = document.createElement('p');
  note.textContent = ready ? t('This phone has checked in with CollieSocket. Delivery is not guaranteed.')
    : unavailable ? t('Recovery unavailable. Check the enrollment and refresh this list.')
    : t('Waiting for this phone to check in. Only timed delivery is available.');
  details.append(summary, note, fields, modeNote, actions, msg, statuses);
  return details;
}

function showRecoveryKey(info) {
  recoveryKeyInfo = info || null;
  if (!desktopTransport) return;
  $('recovery-key-state').hidden = true;
  $('recovery-key-facts').hidden = !recoveryKeyInfo;
  $('recovery-fingerprint').textContent = recoveryKeyInfo?.fingerprint || '';
}

async function refreshRecoveryKey() {
  if (!desktopTransport) return;
  try {
    showRecoveryKey(await invoke('recovery_key_info'));
  } catch (error) {
    say($('recovery-key-state'), errorDetail(error) || t('Could not inspect local recovery key.'), 'bad');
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
    msg.textContent = t('Passphrases do not match.');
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

const PHONE_EDITIONS = { 'collieim-android': 'Collie IM', 'collieim-android-trailblazer': 'TrailBlazer Beta' };
// A push server may still hold an erase for this long after Pack stops sending it.
const ERASE_IN_FLIGHT_SECONDS = 6 * 3600 + 60;
let remotePhones = [];
let remoteShown = '';

function phoneName(phone) {
  return phone.label?.trim() || PHONE_EDITIONS[phone.product] || t('Phone');
}

/** Must match what Pack's core expects. */
function phoneConfirmation(phone) {
  return phone.label?.trim() || phone.installation_id.slice(-8);
}

function remoteCommandText(command, now = Date.now() / 1000) {
  const lock = command.action === 'lock';
  const time = (seconds) => new Date(seconds * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
  const sent = command.last_sent_at ? time(command.last_sent_at) : '';
  if (command.state === 'cancelled') {
    const until = (command.last_sent_at || 0) + ERASE_IN_FLIGHT_SECONDS;
    if (lock || until <= now) return null;
    return t('Erase cancelled. It was already sent, so it can still run until {time}.', { time: time(until) });
  }
  if (command.state === 'superseded') return null;
  if (command.state === 'expired') {
    if (sent) return lock ? t('Lock expired. Last sent {sent}.', { sent }) : t('Erase expired. Last sent {sent}.', { sent });
    return lock ? t('Lock expired before it could be sent.') : t('Erase expired before it could be sent.');
  }
  if (command.state === 'failed') return lock ? t('Lock could not be sent.') : t('Erase could not be sent.');
  if (!sent) return lock ? t('Lock waiting to be sent.') : t('Erase waiting to be sent.');
  const text = lock ? t('Lock sent {sent}. The phone cannot confirm it.', { sent }) : t('Erase sent {sent}. The phone cannot confirm it.', { sent });
  return command.until_cancelled ? `${text} ${t('Pack sends it again until you cancel.')}` : text;
}

function openErase(phone) {
  return phone.commands.find((c) => c.action === 'erase' && c.until_cancelled && ['queued', 'sent'].includes(c.state));
}

function remotePhoneCard(phone) {
  const card = document.createElement('section');
  card.className = 'device-recovery-status remote-phone';
  const add = (tag, text, className) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    node.textContent = text;
    card.append(node);
    return node;
  };
  const row = document.createElement('div');
  row.className = 'row';
  const button = (text, className, action) => {
    const node = document.createElement('button');
    node.type = 'button';
    node.className = `${className} device-recovery-action`;
    node.textContent = text;
    node.setAttribute('aria-label', `${text.replace('…', '')}: ${phoneName(phone)}`);
    node.disabled = recoveryBusy;
    node.addEventListener('click', () => action(node));
    row.append(node);
  };

  add('strong', phoneName(phone));
  const waiting = phone.state !== 'approved';
  const allowed = phone.lock_allowed || phone.erase_allowed;
  if (waiting) {
    add('p', phone.lock_allowed && phone.erase_allowed ? t('Wants to be paired. This computer could lock and erase.')
      : phone.lock_allowed ? t('Wants to be paired. This computer could lock.')
      : phone.erase_allowed ? t('Wants to be paired. This computer could erase.')
      : t('Wants to be paired. This computer could do nothing yet.'));
    const code = add('p', t('Phone code: '));
    code.append(Object.assign(document.createElement('code'), { textContent: phone.fingerprint }));
    button(t('Approve…'), '', (node) => approvePhone(phone, node));
    button(t('Ignore'), 'secondary', (node) => removePhone(phone, node));
  } else {
    if (!allowed) add('p', t('Remote lock and erase are both off on this phone.'));
    if (!phone.signal_linked) add('p', t('Not linked to Signal here. Remote lock and erase still work.'));
    if (phone.address_gone) add('p', t('The phone’s push address stopped working. Commands wait until Collie IM reports a new one.'), 'bad');
    if (phone.lock_allowed) button(t('Lock…'), 'secondary', (node) => sendToPhone(phone, 'lock', node));
    if (phone.erase_allowed && !openErase(phone)) button(t('Erase…'), 'danger', (node) => sendToPhone(phone, 'erase', node));
    for (const command of phone.commands.slice(0, 5)) {
      const text = remoteCommandText(command);
      if (text) add('p', text);
      if (['queued', 'sent'].includes(command.state)) {
        const name = command.action === 'lock' ? t('Cancel lock') : t('Cancel erase');
        button(name, 'secondary', () => remoteChange('remote_cancel', { commandId: command.command_id }));
      }
    }
    button(t('Remove…'), 'secondary', (node) => removePhone(phone, node));
  }
  card.append(row);
  return card;
}

function showRemotePhones(phones) {
  // Redrawing would take the focus away, so only do it for a change.
  const next = JSON.stringify([phones, recoveryBusy]);
  if (next === remoteShown) return;
  remoteShown = next;
  remotePhones = phones;
  $('remote-phones').replaceChildren(...phones.map(remotePhoneCard));
}

async function refreshRemotePhones() {
  if (!desktopTransport || recoveryBusy) return;
  try {
    const phones = await invoke('remote_phones');
    if (recoveryBusy) return;
    $('recovery-key-state').hidden = true;
    showRemotePhones(phones);
  } catch (error) {
    say($('recovery-key-state'), errorDetail(error) || t('Could not load the paired phones.'), 'bad');
    $('recovery-key-state').hidden = false;
  }
}

/** Returns false when it failed, after showing why. */
async function remoteChange(command, args, done = '') {
  if (recoveryBusy) return false;
  recoveryBusy = true;
  showRemotePhones(remotePhones);
  syncHostControls();
  feedback('recovery-key-msg', '');
  let ok = true;
  try {
    await invoke(command, args);
    if (done) feedback('recovery-key-msg', done, 'ok');
  } catch (error) {
    ok = false;
    feedback('recovery-key-msg', errorDetail(error) || t('This did not work. Try again.'), 'bad');
  } finally {
    recoveryBusy = false;
    syncHostControls();
  }
  await refreshRemotePhones();
  return ok;
}

async function approvePhone(phone, trigger) {
  const accepted = await confirmAction({
    title: t('Approve {phone}?', { phone: phoneName(phone) }),
    confirmLabel: t('The codes match'),
    trigger,
    paragraphs: [t('Phone code: {fingerprint}', { fingerprint: phone.fingerprint }), t('Approve only if Collie IM on your phone shows exactly this phone code.')]
  });
  if (!accepted) return;
  const args = { installationId: phone.installation_id, fingerprint: phone.fingerprint };
  if (await remoteChange('remote_approve', args, t('{phone} is paired.', { phone: phoneName(phone) }))) $('remote-add-box').hidden = true;
}

async function removePhone(phone, trigger) {
  const pending = openErase(phone);
  const accepted = await confirmAction({
    title: t('Remove {phone}?', { phone: phoneName(phone) }),
    confirmLabel: t('Remove phone'),
    trigger,
    paragraphs: [
      ...(pending ? [t('An erase is still waiting for this phone. Removing the phone cancels that erase.')] : []),
      t('This computer will no longer be able to lock or erase it. To undo this, you need the phone.')
    ]
  });
  if (accepted) await remoteChange('remote_remove', { installationId: phone.installation_id });
}

async function sendToPhone(phone, action, trigger) {
  const name = phoneName(phone);
  const answer = action === 'lock'
    ? await confirmRecoveryLock({
      title: t('Lock Collie IM on {name}?', { name }),
      trigger,
      paragraphs: [t('Collie IM then needs its passphrase to open. If the phone stays offline for 24 hours, the lock is dropped.')]
    })
    : await confirmRecoveryErase({
      title: t('Erase Collie IM on {name}?', { name }),
      trigger,
      allowedConfirmations: [phoneConfirmation(phone)],
      expectedHint: phoneConfirmation(phone),
      paragraphs: [
        t('This permanently erases all Collie IM messages, keys and settings on the phone. It does not erase the rest of the phone.'),
        t('If the phone is offline, Pack keeps trying until you cancel. The phone cannot confirm the erase.')
      ]
    });
  if (!answer) return;
  const secret = action === 'lock' ? { passphrase: answer } : answer;
  await remoteChange('remote_send', { installationId: phone.installation_id, action, ...secret });
}

async function chooseRecoveryKey(trigger, replace) {
  const passphrase = await promptRecoveryKeygen({
    title: replace ? t('Replace this computer’s key?') : t('Choose a passphrase'),
    confirmLabel: replace ? t('Replace key') : t('Continue'),
    trigger,
    paragraphs: replace
      ? [t('Every paired phone stops accepting commands from this computer until you pair it again.')]
      : [t('Pack asks for this passphrase each time you lock or erase a phone. It cannot be recovered if you forget it.')]
  });
  if (!passphrase || !await remoteChange('recovery_keygen', { passphrase, replace })) return false;
  $('remote-add-box').hidden = true;
  await refreshRecoveryKey();
  return !!recoveryKeyInfo;
}

if (desktopTransport) {
  $('remote-add').addEventListener('click', async ({ currentTarget }) => {
    if (recoveryBusy || (!recoveryKeyInfo && !await chooseRecoveryKey(currentTarget, false))) return;
    try {
      const shown = await invoke('remote_add_phone');
      drawPairingQr(shown.size, shown.path, $('remote-qr'));
      $('remote-code').textContent = shown.code;
      $('remote-add-box').hidden = false;
      feedback('recovery-key-msg', '');
    } catch (error) {
      feedback('recovery-key-msg', errorDetail(error) || t('Could not show the code.'), 'bad');
    }
  });
  $('remote-add-close').addEventListener('click', () => {
    $('remote-add-box').hidden = true;
    $('remote-add').focus();
  });
  $('remote-copy').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText($('remote-code').textContent);
      feedback('recovery-key-msg', t('Code copied.'), 'ok');
    } catch {
      feedback('recovery-key-msg', t('Could not copy the code. Select it and copy it yourself.'), 'bad');
    }
  });
  $('remote-paste').addEventListener('click', async () => {
    const added = await remoteChange('remote_paste', { details: $('remote-details').value }, t('Phone added. Compare its code and approve it.'));
    if (added) $('remote-details').value = '';
  });
  $('recovery-keygen').addEventListener('click', ({ currentTarget }) => {
    if (!recoveryBusy) void chooseRecoveryKey(currentTarget, true);
  });
  $('recovery-disable').addEventListener('click', async () => {
    try {
      await invoke('configure_recovery_endpoint', { endpoint: null });
      oldAddress = false;
      $('recovery-disable').hidden = true;
      feedback('recovery-config-msg', t('Restart Pack background services to apply this.'), 'ok');
    } catch (error) {
      feedback('recovery-config-msg', errorDetail(error) || t('Could not turn it off.'), 'bad');
    }
  });
  void invoke('recovery_endpoint').then((endpoint) => {
    oldAddress = !!endpoint;
    showOldRecovery();
  }).catch(() => {});
  $('recovery-key-panel').addEventListener('toggle', () => { void refreshRemotePhones(); });
  setInterval(() => { if ($('recovery-key-panel').open && !document.hidden) void refreshRemotePhones(); }, 5000);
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
  if (hostingState === 'loading') recovery = t('Checking Pack status…');
  else if (hostingState === 'auth_required' || hostingState === 'auth_rejected') recovery = t('Sign in with the current web session token to check Pack status and continue phone setup.');
  else if (hostingState === 'unreachable') recovery = t('Pack could not verify its current status. Check that the headless web server is running, then retry.');
  else if (hostingState !== 'running') recovery = t('Start background services in Overview before continuing phone setup.');
  else if (hostingStatusUncertain) recovery = t('The latest status could not be verified. Refresh Pack status before continuing.');
  else if (!hosting?.devices_verified) recovery = t('Pack couldn’t check which devices are paired. Open Accounts & devices to review them.');
  else if (setupStep === 'pushes' && managed && !managedReady) recovery = t('The saved Pack push server is not ready. Recover it in Collie Whistle & public access before continuing.');
  else if (setupStep === 'ntfy' && managedSelected && managed && managed.active === false) recovery = t('The saved Pack push server is unavailable. Recover it in Collie Whistle & public access before configuring ntfy.');
  else if (setupStep === 'ntfy' && managedSelected && !managedReady) recovery = t('Choose a ready Pack push server or choose an allowed external HTTPS server in step 1.');
  else if (setupStep === 'ntfy' && !managedSelected && !canUseExternal) recovery = t('Choose an allowed push server in step 1 before configuring ntfy.');
  else if (setupStep === 'pair' && managedSelected && !managedReady) recovery = t('Choose and configure a ready Pack push server before pairing.');
  else if (setupStep === 'pair' && !managedSelected && !canUseExternal) recovery = t('Choose and configure an allowed push server in step 1 before pairing.');
  else if (setupStep === 'pair' && canUseExternal && !validExternalUrl) recovery = t('Fix or clear the optional external HTTPS server URL in step 2 before pairing.');
  else if (setupStep === 'pair' && paired && !setupPairingAccepted) recovery = t('Pack already sees an authorized device. Open Accounts & devices to add another account or a linked device.');
  else if (setupStep === 'test' && !paired) recovery = t('Pair Collie IM and wait for Pack to verify the authorized device before testing delivery.');
  say($('setup-recovery-text'), recovery);
  $('setup-recovery').hidden = !recovery;
  $('setup-retry').hidden = !['unreachable', 'loading'].includes(hostingState) && !hostingStatusUncertain;
  $('setup-sign-in').hidden = !['auth_required', 'auth_rejected'].includes(hostingState);
  $('setup-overview').hidden = hostingState !== 'stopped';
  const blocked = needsRecovery || !!recovery;
  for (const step of steps) $('setup-panel-' + step).hidden = blocked || step !== setupStep;
  $('setup-live-status').hidden = !hosting || !hosting.devices_verified;
  if (hosting?.devices_verified) say($('setup-live-status'), paired
    ? t('Pack has verified at least one authorized device. Phone delivery remains untested.')
    : t('Pack has verified that no phone is paired yet.'));
  for (const item of document.querySelectorAll('#setup-steps [data-step]')) {
    if (item.dataset.step === setupStep) item.setAttribute('aria-current', 'step'); else item.removeAttribute('aria-current');
  }
  $('setup-back').hidden = index <= 0;
  $('setup-next').hidden = blocked || setupStep === 'test';
  $('setup-next').textContent = setupStep === 'pushes' ? t('Continue to distributor') : setupStep === 'ntfy' ? t('Continue to pairing') : t('Continue to test');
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
  $('setup-observed-state').textContent = !hosting ? t('Pack has no current status to report.')
    : !hosting.devices_verified ? t('Pack could not verify authorized devices.')
    : paired ? t('Pack reports an authorized device. This does not confirm that a notification reached the phone.')
    : t('Pack reports no authorized device yet. Pair Collie IM before testing delivery.');
  $('setup-password-show').textContent = passwordVisible ? t('Hide') : t('Show');
  $('setup-password-show').setAttribute('aria-label', passwordVisible ? t('Hide subscriber password') : t('Show subscriber password'));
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
  $('enroll-title').textContent = selectedAccount ? packText.devices.add_linked : addAccount ? packText.devices.add_account : packText.nav.devices;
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
  const text = packText.service;
  if (paused) return [text.paused, ''];
  if (!s || s.state === 'stopped') return [text.stopped, ''];
  if (s.state === 'not-enrolled') return [text.not_enrolled, ''];
  if (s.state === 'running') return s.responding ? [text.running, 'ok'] : [text.starting, ''];
  if (s.last_exit && s.last_exit !== 'stopped') return [`${text.restarting} (${s.last_exit})`, 'bad'];
  return [text.starting, ''];
}

const encryptedPush = packText.devices.encrypted;
const legacyPush = packText.devices.legacy;
const unknownPush = packText.devices.unknown_mode;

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
  if (device.mode === 'molly_primary') return packText.devices.molly_primary;
  return deviceLabel(device) || (device.is_primary === true ? packText.devices.primary
    : device.is_primary === false ? packText.devices.linked : packText.devices.unnamed);
}

function deviceStateText(device) {
  const text = packText.device_state;
  if (['revoked', 'stale', 'provider_rejected'].includes(device.state)) return text[device.state];
  return device.active === true ? text.active : device.active === false ? text.inactive : text.unknown;
}

function unavailableSummary() {
  if (hostingState === 'loading') return [t('Checking…'), ''];
  if (hostingState === 'auth_required') return [t('Sign in to view status'), ''];
  if (hostingState === 'auth_rejected') return [t('Session token rejected'), 'bad'];
  if (hostingState === 'unreachable') return [t('Web server unreachable'), 'bad'];
  return [t('Stopped (background services are off)'), ''];
}

let lastDevices;
function accountLabels(devices) {
  const accounts = [...new Set(devices.map(device => device.account_id).filter(Boolean))];
  const base = new Map(accounts.map(id => {
    const rows = devices.filter(device => device.account_id === id);
    const primary = rows.find(d => d.is_primary === true) || rows.find(d => d.is_primary == null);
    const label = primary && deviceLabel(primary);
    return [id, label && label !== packText.devices.primary ? label : t('Signal account')];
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
      label = t('{name} (ID ending in {id})', { name, id: id.slice(-length) });
      while (used.has(label) && length < id.length) {
        length = Math.min(id.length, length + 4);
        label = t('{name} (ID ending in {id})', { name, id: id.slice(-length) });
      }
      if (used.has(label)) {
        let number = accounts.indexOf(id) + 1;
        label = t('{name} (account {number})', { name, number });
        while (used.has(label)) label = t('{name} (account {number})', { name, number: ++number });
      }
    }
    if (used.has(label)) {
      let number = accounts.indexOf(id) + 1;
      label = t('{name} (account {number})', { name, number });
      while (used.has(label)) label = t('{name} (account {number})', { name, number: ++number });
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
  const emptyText = hostingState === 'loading' ? t('Checking authorized devices…')
    : hostingState === 'auth_required' ? t('Sign in with your web session token to view authorized devices.')
    : hostingState === 'auth_rejected' ? t('Your session token was rejected. Sign in again to view authorized devices.')
    : hostingState === 'unreachable' ? t('Could not reach the Collie Pack web server to load authorized devices.')
    : !st ? t('Start background services in Overview to view authorized devices.')
    : st.devices_verified ? t('No devices paired yet.')
    : t('Pack could not verify authorized devices from CollieSocket yet.');
  say(empty, emptyText, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'bad' : '');
  list.hidden = devices.length === 0;
  const active = devices.filter(d => d.active === true && (d.mode !== 'molly_primary' || st?.molly_origin));
  const modes = new Set(active.map(modeText));
  const encrypted = modes.has(encryptedPush);
  const legacy = modes.has(legacyPush);
  const incomplete = modes.has(unknownPush) || devices.some(d => d.active == null)
    || (st?.devices_verified === false && (st.enrolled || devices.length > 0));
  const known = encrypted && legacy ? t('Mixed encrypted and legacy push')
    : encrypted ? encryptedPush : legacy ? legacyPush : '';
  const relayModeLabel = incomplete ? (known ? `${known} · ${t('Some devices unverified')}` : unknownPush) : known;
  const relayBadgeClass = !relayModeLabel ? 'badge'
    : (legacy ? 'badge warn' : incomplete ? 'badge neutral' : 'badge');
  feedback('relay-mode', relayModeLabel, relayBadgeClass);
  $('legacy-push-note').hidden = !legacy || (desktopTransport && devices.some(d => d.mode === 'molly_primary'));
  // Barkup exists only on the desktop. CollieSocket can hand its offer to active encrypted v4 phones.
  const backupAvailable = desktopTransport && st?.barkup?.available === true;
  const takesBackup = (d) => backupAvailable && d.mode === 'encrypted_v4' && d.active === true && d.account_id && d.receiver_id;
  $('backup-accounts').hidden = new Set(devices.filter(takesBackup).map(d => d.account_id)).size < 2;
  $('backup-paused').hidden = st?.relay_enabled !== false || !devices.some(takesBackup);
  const key = JSON.stringify([devices, st?.molly_origin, st?.devices_verified, st?.pairing_host_label, backupAvailable]);
  if (key === lastDevices) return;
  lastDevices = key;
  const endpoints = $('relay-endpoints');
  const origins = [...new Set(active.map(d => d.endpoint_origin || t('Push server unverified')))];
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
    name.textContent = accountNames.get(id) || t('Other devices');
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
      add.textContent = packText.devices.add_linked;
      add.setAttribute('aria-label', t('Add linked device to {name}', { name: name.textContent }));
      header.append(add);
    }
    const bridge = document.createElement('p');
    bridge.className = 'note';
    bridge.textContent = bridges.get(id)
      ? t('Paired with CollieSocket on this computer')
      : t('CollieSocket couldn’t verify this account’s pairing');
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
            message.textContent = t('Open this address in your browser: {url}', { url: link.href });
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
    const role = device.is_primary === true ? packText.devices.primary : device.is_primary === false ? packText.devices.linked : '';
    const baseTitle = deviceBaseTitle(device);
    title.textContent = titleCounts.get(baseTitle) > 1 && device.receiver_id
      ? `${baseTitle} · …${device.receiver_id.slice(-8)}` : baseTitle;
    const badge = document.createElement('span');
    const mode = modeText(device);
    badge.className = modeBadgeClass(mode);
    badge.textContent = mode;
    heading.append(title, badge);
    const endpoint = document.createElement('p');
    const activity = device.mode === 'molly_primary' && !st?.molly_origin ? t('Molly notifications off')
      : device.mode === 'molly_primary' && device.active ? t('Registered') : deviceStateText(device);
    const originText = device.endpoint_origin || (device.active === true ? t('Push server unverified') : '');
    endpoint.textContent = [role === baseTitle ? '' : role, activity, originText].filter(Boolean).join(' · ');
    item.append(heading, endpoint);
    if (device.state === 'provider_rejected') {
      const hint = document.createElement('p');
      hint.className = 'note';
      hint.textContent = packText.devices.rejected_note;
      item.append(hint);
    } else if (device.state === 'stale') {
      const hint = document.createElement('p');
      hint.className = 'note';
      hint.textContent = packText.devices.stale_note;
      item.append(hint);
    }
    if (device.mode === 'encrypted_v4' && device.active === true && device.account_id && device.receiver_id) {
      const accessibleName = titleCounts.get(baseTitle) > 1
        ? t('{name} (ID ending in {id})', { name: baseTitle, id: device.receiver_id.slice(-8) })
        : baseTitle;
      if (takesBackup(device)) {
        const backup = document.createElement('button');
        backup.className = 'secondary device-backup';
        backup.type = 'button';
        backup.textContent = t('Also back up this phone');
        backup.setAttribute('aria-label', t('Also back up this phone: {name}', { name: accessibleName }));
        backup.addEventListener('click', () => backUpPhone(device, accessibleName, backup));
        item.append(backup);
      }
      const revoke = document.createElement('button');
      revoke.className = 'secondary device-revoke';
      revoke.type = 'button';
      revoke.textContent = packText.devices.revoke;
      revoke.setAttribute('aria-label', t('Revoke push access for {name}', { name: accessibleName }));
      revoke.addEventListener('click', async () => {
        const prompt = `${t('Revoke push access for {name}?', { name: accessibleName })}\n\n${packText.devices.revoke_note}`;
        if (!window.confirm(prompt)) return;
        revoke.disabled = true;
        feedback('devices-result', '');
        try {
          await invoke('enrollment_revoke', { accountId: device.account_id, receiverId: device.receiver_id });
          feedback('devices-result', t('Push access revoked for {name}.', { name: accessibleName }), 'ok');
          await refreshHosting();
        } catch {
          feedback('devices-result', t('Could not revoke push access for {name}. Refresh the device list and try again.', { name: accessibleName }), 'bad');
        } finally { revoke.disabled = false; }
      });
      item.append(revoke);
    }
    groups.get(device.account_id).append(item);
  }
}

let hosting;
let hostingStatusAt = 0;
let hostingStatusUncertain = false;
let stopAwaitingConfirmation = false;
let stopConnectionError = '';
const pendingActions = new Set();
let pairingRetirementBusy = false;
let hostingPollSeq = 0;
let hostingPollActive = false;
let hostingStateEpoch = 0;

function syncHostControls() {
  const lifecycle = pendingActions.has('lifecycle');
  const route = pendingActions.has('route');
  const local = pendingActions.has('local');
  const busy = pendingActions.size > 0 || kupBusy || pairingRetirementBusy;
  const any = busy || hostingStatusUncertain;
  $('start-stop').disabled = busy || (hostingStatusUncertain && !stopConnectionError);
  $('relay-toggle').disabled = any || !hosting;
  $('local-toggle').disabled = any || !hosting;
  for (const id of ['remote-clear', 'remote-change']) if ($(id)) $(id).disabled = any;
  if ($('remote-check')) $('remote-check').disabled = lifecycle || route || hosting?.remote?.active === false;
  $('remote-save').disabled = any || !routeKind();
  $('remote-cancel').disabled = any;
  for (const id of ['kup-set', 'kup-restore']) if ($(id)) $(id).disabled = any || !kup || kup.state === 'not_running' || kup.state === 'error';
  for (const button of document.querySelectorAll('.device-revoke')) button.disabled = any;
  for (const button of document.querySelectorAll('.device-backup')) {
    const paused = hosting?.relay_enabled === false;
    button.disabled = any || !!barkupPairing || paused;
    if (paused) button.setAttribute('aria-describedby', 'backup-paused');
    else button.removeAttribute('aria-describedby');
  }
  for (const button of document.querySelectorAll('.device-recovery-lock, .device-recovery-erase, .device-recovery-check, .device-recovery-cancel')) {
    button.disabled = any || recoveryBusy || button.dataset.modeDisabled === '1';
  }
  if ($('recovery-keygen')) $('recovery-keygen').disabled = recoveryBusy;
  for (const id of ['remote-add', 'remote-paste']) if ($(id)) $(id).disabled = recoveryBusy;
  if (desktopTransport) {
    showBarkup(hosting);
    checkBackupServices();
  }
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
    feedback('pair-msg', t('The saved push server changed in another Pack client. Checking whether the old QR is still active…'), 'bad');
    void reconcileStalePairing(staleSession);
  }
  if (activeConfirm?.guard && !activeConfirm.guard()) finishConfirm(false);
  const remote = st?.remote;
  const local = st?.local_provider_enabled;

  if (!st) {
    const [text, cls] = unavailableSummary();
    say($('colliesocket'), text, cls);
    say($('whistle'), text, cls);
    say($('phone-server-config'), t('Push server configuration cannot be checked until Pack status is available.'), cls);
    say($('phone-whistle-status'), text, cls);
    say($('kde-whistle-status'), desktopTransport ? text : t('Desktop-only job'), cls);
  } else {
    say($('colliesocket'), ...sidecarText(st.colliesocket, { paused: !st.relay_enabled }));
    say($('whistle'), ...(local ? (st.whistle.responding ? [t('Ready'), 'ok'] : sidecarText(st.whistle)) : [t('Off'), '']));
    const phoneConfig = remote ? t('Pack push server saved: {url}', { url: remote.public_url }) : t('Host your own push server here if you want to use this computer for delivery.');
    say($('phone-server-config'), phoneConfig);
    const phoneStatus = !remote ? [t('Off (optional)'), '']
      : remote.active === false ? [t('Saved configuration · unavailable'), 'bad']
      : remote.provider?.responding ? [t('Ready'), 'ok'] : sidecarText(remote.provider);
    say($('phone-whistle-status'), ...phoneStatus);
    const kdeStatus = !desktopTransport ? [t('Desktop-only job'), '']
      : !local ? [t('Off'), '']
      : st.whistle?.responding ? [t('Ready on this computer'), 'ok'] : sidecarText(st.whistle);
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
      ? ready ? t('Pack’s push server is ready at {url}. Continue with ntfy or Collie Fetch.', { url: remote.public_url })
        : t('Pack’s push server is saved at {url}, but is unavailable. Recover it before configuring your distributor.', { url: remote.public_url })
      : t('Already using ntfy? You can keep your push server.');
    $('start-phone-setup').textContent = configured && ready ? t('Continue phone setup') : configured ? t('Recover phone setup') : t('Set up phone notifications');
    $('start-phone-setup').href = setupHash(configured && ready ? 'ntfy' : 'pushes');
  }

  const provider = {
    this_computer: [packText.provider.this_computer, 'route-state ok'],
    external: [packText.provider.external, 'route-state'],
    different_origin: [packText.provider.different_origin, 'route-state bad'],
    public_unavailable: [packText.provider.public_unavailable, 'route-state bad'],
    no_active_device: [packText.provider.no_active_device, 'route-state'],
    unverified: [packText.provider.unverified, 'route-state']
  };
  const routeState = st ? (provider[st.phone_provider] || provider.unverified)
    : hostingState === 'loading' ? [t('Checking…'), 'route-state']
    : hostingState === 'auth_required' ? [t('Sign in to check'), 'route-state']
    : hostingState === 'auth_rejected' ? [t('Session token rejected'), 'route-state bad']
    : hostingState === 'unreachable' ? [t('Web server unreachable'), 'route-state bad']
    : [t('Background services stopped'), 'route-state'];
  say($('provider-route'), routeState[0], routeState[1]);

  const policyNote = remote?.endpoint_policy === 'allow_external'
    ? t('External push servers are currently allowed by CollieSocket’s configuration.')
    : t('Pack currently allows only its own public push server. Point ntfy at {url} and pair again, or allow external push servers in Collie Whistle & public access.', { url: remote?.public_url });
  let warning = '';
  if (remote && st.phone_provider === 'different_origin') {
    warning = `${t('At least one paired device is set up to receive push from a server other than {url}.', { url: remote.public_url })} ${policyNote}`;
  } else if (remote && st.phone_provider === 'unverified' && st.enrolled) {
    warning = t('Pack cannot verify whether your phone is set up to receive push from {url}.', { url: remote.public_url });
  } else if (remote && st.phone_provider === 'public_unavailable') {
    warning = t('Your phone is set up for {url}, but Pack’s public push server is not ready yet. Check Collie Whistle & public access.', { url: remote.public_url });
  }
  $('provider-warning').textContent = warning;
  $('provider-warning').hidden = !warning;

  const customize = (id, visible, label) => {
    $(id).hidden = !visible;
    $(id).textContent = label;
  };
  customize('relay-toggle', !!st, st?.relay_enabled ? t('Pause CollieSocket') : t('Resume CollieSocket'));
  customize('local-toggle', !!st, local ? t('Turn off local server') : t('Turn on local server'));
  customize('start-stop', desktopTransport || (!!webToken && !['loading', 'unreachable'].includes(hostingState)), st && !stopConnectionError ? t('Stop all background services') : t('Start background services'));

  const bgText = hostingState === 'loading' ? t('Checking background services…')
    : hostingState === 'auth_required' ? t('Sign in with the session token printed by collie-pack-headless web to manage background services.')
    : hostingState === 'auth_rejected' ? t('That session token was rejected. Select Sign in with token and paste the current token from collie-pack-headless web.')
    : hostingState === 'unreachable' && !st ? t('Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.')
    : st ? (hostingStatusUncertain
      ? t('Showing last known status from {time}; the latest check failed, so the current service state is unknown.', { time: secondsAgo(Math.max(1, (Date.now() - hostingStatusAt) / 1000)) })
      : desktopTransport
      ? (kdeDesktop ? t('Hosting continues when you close this window. Reopen Pack from the system tray.') : t('Hosting continues when you close this window. Reopen Collie Pack to manage it.'))
      : t('Background services are running. Closing this browser tab leaves hosting active.'))
    : (desktopTransport
      ? t('Background services are stopped for this session. Start them here, or reopen Pack to start them again (start at login also starts them on your next login if enabled).')
      : t('Background services are stopped for this session. Select Start background services to start hosting again.'));
  say($('background-state'), stopConnectionError ? `${bgText} ${stopConnectionError}` : bgText, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'note background-state bad' : 'note background-state');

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
  const [label, style] = hostingState === 'loading' ? [t('Checking…'), '']
    : !st ? [t('Stopped — start background services to manage Barkup.'), '']
    : !barkup ? [t('Restart background services to manage Barkup.'), '']
    : !barkup.available ? [t('Unavailable — the Collie Barkup binary was not found in this install.'), 'bad']
    : !barkup.enabled ? [t('Off'), '']
    : ready ? [barkup.phone ? t('Phone access configured') : t('Ready on this computer'), 'ok']
    : !barkup.service ? [t('Could not start — check local logs.'), 'bad']
    : sidecarText(barkup.service);
  say($('barkup-status'), label, style);
  $('barkup-details').hidden = !barkup;
  $('barkup-location').hidden = !barkup;
  $('barkup-path').textContent = barkup?.data_dir || '';
  $('barkup-toggle').textContent = barkup?.enabled ? t('Stop backups') : t('Start for local apps only');
  $('barkup-help').hidden = !!barkup?.enabled;
  $('barkup-phone').hidden = !!barkup?.enabled && !barkup.phone;
  $('barkup-phone').textContent = !barkup?.enabled ? t('Enable phone backups')
    : !$('barkup-phone-box').hidden ? t('Hide QR code') : t('Pair a phone');
  $('barkup-toggle').disabled = pendingActions.size > 0 || kupBusy || hostingStatusUncertain || barkupPairing || pairingRetirementBusy || !(barkup?.enabled || barkup?.available);
  $('barkup-phone').disabled = $('barkup-toggle').disabled || (barkup?.enabled && (!ready || !$('barkup-offer').hidden));
  const tunnel = $('barkup-tunnel');
  const origin = st?.remote?.public_url;
  $('barkup-access').hidden = !barkup?.enabled || !barkup.phone;
  tunnel.checked = barkup?.tunnel === true;
  $('barkup-access-summary').textContent = tunnel.checked ? t('Backups away from home are on') : t('Backups away from home');
  tunnel.disabled = $('barkup-toggle').disabled || (!origin && !tunnel.checked);
  $('barkup-route').hidden = !!origin;
  $('barkup-tunnel-help').textContent = origin
    ? t('Use your notification tunnel at {origin} for encrypted backups. Scan a fresh QR after enabling access or changing the hostname.', { origin })
    : t('To back up away from home, set up public access first.');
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
    feedback('barkup-message', t('Code expired. Create a new code to try again.'));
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
      ? t('Choose Connect a local app to create a code.')
      : t('Server stopped. Your backups are still on this computer.'),
    failurePrefix: turningOn ? t('Could not turn on Collie Barkup') : t('Could not turn off Collie Barkup')
  });
});
$('barkup-tunnel').addEventListener('change', ({ currentTarget }) => {
  const tunnel = currentTarget.checked;
  clearBarkupOffer();
  hostAction('barkup', currentTarget, 'barkup-message', 'set_barkup', { enabled: true, phone: true, tunnel }, {
    success: tunnel ? t('Away access enabled. Pair your phone again with a fresh QR code.') : t('Phone backups now use your private network only.'),
    failurePrefix: t('Could not change backup access')
  });
});
$('barkup-phone').addEventListener('click', async () => {
  if (!hosting?.barkup?.enabled) {
    await hostAction('barkup', $('barkup-phone'), 'barkup-message', 'set_barkup', { enabled: true, phone: true, tunnel: false }, {
      success: t('When ready, select Pair a phone to show a one-time QR code.')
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
  feedback('barkup-message', t('Creating a one-time code…'));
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
        ? t('Could not create a pairing code: {detail}', { detail })
        : t('Could not create a pairing code. Check that Barkup is ready and try again.'), 'bad');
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
    feedback('barkup-message', t('Code copied.'), 'ok');
  } catch {
    payload.focus();
    payload.select();
    feedback('barkup-message', t('Clipboard access is unavailable. Press Ctrl+C to copy the selected code.'));
  }
});

// "Also back up this phone": Pack gives Barkup's one-time offer to CollieSocket, which sends it to the phone.
// This page gets only the number that the owner types there, and keeps it only while the dialog shows it.
const backupErrors = {
  no_answer: t('CollieSocket did not confirm that it sent the request. If one still arrives on your phone, decline it.'),
  number_mismatch: t('CollieSocket reported a different number than Pack, so do not trust the request on your phone. Decline it and scan the QR code instead.'),
  pipe_required: t('CollieSocket could not read the backup offer from Pack. Try again.'),
  offer_too_large: t('The backup offer is too large to send to a phone. Scan the QR code instead.'),
  invalid_offer: t('CollieSocket did not accept the backup offer. If backups away from home are on, your public address must be a domain name. Check it, or scan the QR code instead.'),
  offer_expired: t('The backup offer expired before it was sent. Check this computer’s clock and try again.'),
  account_not_allowed: t('CollieSocket’s settings do not allow this account.'),
  no_such_receiver: t('CollieSocket no longer knows this phone. Connect it again in Accounts & devices.'),
  receiver_id_required: t('CollieSocket could not tell which phone you mean. Refresh Accounts & devices and try again.'),
  receiver_inactive: t('This phone’s connection is no longer active. Open Collie on the phone. If that does not help, connect the phone again.'),
  receiver_not_encrypted_v4: t('This phone uses an older kind of notifications that cannot carry a backup offer. Connect it again, or scan the QR code instead.'),
  receiver_changed: t('This phone’s connection just changed, so nothing was sent. Try again.'),
  destination_not_allowed: t('CollieSocket may not send to this phone’s push server, or could not find its address. Check your internet connection and push server settings.'),
  provider_refused: t('The push server refused the request. Check your push server and try again.'),
  provider_unreachable: t('The push server did not answer. If a request still arrives on your phone, decline it. Check your internet connection and try again.'),
  state_unavailable: t('CollieSocket could not read its saved data. Restart background services and try again.')
};
const backupDialog = $('backup-dialog');
let backupTarget = null; // The phone the dialog is about. A new object for each attempt, so late answers are ignored.
let backupShown = null; // What belongs to the number on screen.

function forgetBackupNumber() {
  backupShown = null;
  $('backup-code').textContent = '';
  $('backup-code').removeAttribute('aria-label');
  $('backup-expiry').textContent = '';
  $('backup-number').hidden = true;
}
/** Show one state of the dialog. Without `retry` there is nothing to try again. */
function showBackup(text, cls = '', retry = false) {
  forgetBackupNumber();
  feedback('backup-status', text, cls);
  // Hiding the focused action would leave keyboard focus nowhere.
  if (!retry && [$('backup-retry'), $('backup-qr')].includes(document.activeElement)) $('backup-close').focus();
  $('backup-retry').hidden = $('backup-qr').hidden = !retry;
  $('backup-retry').classList.remove('secondary');
}
function closeBackup() {
  if (!backupTarget) return;
  const sent = backupTarget.sent;
  backupTarget = null;
  showBackup('');
  if (backupDialog.open) backupDialog.close();
  if (sent) feedback('devices-result', t('If your phone still shows a backup request that you did not finish, decline it.'));
}
// This event comes late: the dialog may already show the next request.
backupDialog.addEventListener('close', () => { if (!backupDialog.open) closeBackup(); });
$('backup-close').addEventListener('click', closeBackup);
$('backup-retry').addEventListener('click', () => offerBackup());
$('backup-qr').addEventListener('click', () => {
  closeBackup();
  location.hash = 'hosting';
  window.addEventListener('hashchange', () => {
    $('barkup-title').scrollIntoView();
    $('barkup-phone').focus();
  }, { once: true });
});
window.addEventListener('hashchange', closeBackup);
window.addEventListener('pagehide', closeBackup);

async function backUpPhone(device, name, trigger) {
  if (backupTarget || pendingActions.size > 0 || kupBusy || pairingRetirementBusy || barkupPairing) return;
  feedback('devices-result', '');
  const needsAccess = () => hosting?.barkup?.available === true && !(hosting.barkup.enabled && hosting.barkup.phone);
  if (needsAccess()) {
    const confirmed = await confirmAction({
      title: t('Turn on phone backups?'), confirmLabel: t('Turn on phone backups'), trigger,
      guard: () => view === 'enroll' && needsAccess(),
      paragraphs: [
        t('This opens port 18083 on this computer’s private network addresses, such as Wi-Fi and Tailscale, so that your phone can reach Collie Barkup. Continue only if you trust the devices on those networks.'),
        t('Your phone encrypts its backups before sending them. This does not turn on backups away from home.'),
        ...(hosting.barkup.enabled ? [t('The backup server now runs for apps on this computer only. It restarts with phone access and keeps your backups.')] : [])
      ]
    });
    if (!confirmed) return;
  }
  $('backup-title').textContent = t('Back up “{name}”', { name });
  backupTarget = { device };
  showBackup('');
  backupDialog.showModal();
  if (needsAccess()) {
    const target = backupTarget;
    const enabled = await hostAction('barkup', trigger, 'backup-status', 'set_barkup', { enabled: true, phone: true, keepTunnel: true }, {
      pending: t('Turning on phone backups…'), success: t('Waiting for the backup server…'), successClass: '',
      failurePrefix: t('Could not turn on phone backups')
    });
    if (target !== backupTarget) return;
    if (!enabled) return showBackup($('backup-status').textContent, 'bad');
    for (let tries = 0; !hosting?.barkup?.service?.responding && tries < 30; tries++) {
      await new Promise(resolve => setTimeout(resolve, 500));
      await refreshHosting({ force: true });
      if (target !== backupTarget) return;
    }
  }
  await offerBackup();
}

async function offerBackup() {
  if (!backupTarget) return;
  const { device } = backupTarget;
  const target = backupTarget = { device, sent: true };
  showBackup(t('Sending a backup request to your phone…'));
  const services = backupServices();
  try {
    const offer = await invoke('barkup_offer_phone', { accountId: device.account_id, receiverId: device.receiver_id });
    if (target !== backupTarget) return;
    const expiry = Date.parse(offer.expires_at);
    if (!/^\d{6}$/.test(offer.confirmation_code) || !(expiry > Date.now())) throw new Error('no_answer');
    showBackup('', '', true);
    $('backup-retry').classList.add('secondary'); // Typing the number comes first.
    backupShown = { expiry, services };
    $('backup-code').textContent = offer.confirmation_code;
    $('backup-code').setAttribute('aria-label', [...offer.confirmation_code].join(' '));
    $('backup-number').hidden = false;
    // In a short window, focus the heading so the number is in view and Tab goes on to the actions.
    if (backupDialog.scrollHeight > backupDialog.clientHeight) $('backup-title').focus();
    checkBackupServices();
    updateBackupClock();
  } catch (error) {
    if (target !== backupTarget) return;
    const detail = errorDetail(error);
    // After any other error, the phone cannot have the request.
    target.sent = ['no_answer', 'number_mismatch', 'provider_unreachable'].includes(detail);
    showBackup(backupErrors[detail] || detail || backupErrors.no_answer, 'bad', true);
    // After a number mismatch the request must be declined, so trying again gets no highlight or focus.
    if (detail === 'number_mismatch') {
      $('backup-retry').classList.add('secondary');
      $('backup-close').focus();
    }
  }
}

/** Changes when Pack's supervisor or Barkup restarts or stops. */
function backupServices() {
  const service = hosting?.barkup?.service;
  return hostingState === 'running' && service?.pid ? `${hosting.supervisor_pid} ${service.pid}` : '';
}
function checkBackupServices() {
  if (backupShown && backupShown.services !== backupServices()) {
    showBackup(t('Background services restarted or stopped, so Pack cleared the number. Decline the request on your phone and try again.'), 'bad', true);
  }
}
function updateBackupClock() {
  if (!backupShown) return;
  const remaining = Math.ceil((backupShown.expiry - Date.now()) / 1000);
  if (remaining <= 0) {
    backupTarget.sent = false;
    showBackup(t('The number expired. If Collie on your phone already says that it is connected, you are done. Otherwise try again.'), '', true);
    return;
  }
  $('backup-expiry').textContent = `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, '0')}`;
}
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
    stopConnectionError = '';
    if (st && st.supervisor_pid !== hosting?.supervisor_pid) stopAwaitingConfirmation = false;
    if (stopAwaitingConfirmation && !st) {
      stopAwaitingConfirmation = false;
      feedback('services-message', desktopTransport
        ? t('Background services stopped for this session. Reopening Collie Pack or logging in with start at login enabled will start them again.')
        : t('Background services stopped for this session.'), 'ok');
    }
    showHosting(st);
    return 'ok';
  } catch (error) {
    if (error?.code === 'stale_auth' || pollId !== hostingPollSeq
      || (!force && startStateEpoch !== hostingStateEpoch) || pendingActions.size > 0
      || (expectedEpoch !== undefined && expectedEpoch !== webAuthEpoch)) return 'stale';
    // Every native socket connection failure has this prefix, even permission errors.
    // After an accepted Stop, allow an explicit restart without claiming shutdown finished.
    const detail = errorDetail(error);
    stopConnectionError = desktopTransport && stopAwaitingConfirmation
      ? detail.match(/^the supervisor is not running \((.+)\)$/)?.[1] || '' : '';
    hostingState = error?.code === 'auth_rejected' ? 'auth_rejected'
      : error?.code === 'unreachable' ? 'unreachable'
      : error?.code === 'auth_required' ? 'auth_required'
      : stopConnectionError ? 'stop_unconfirmed'
      : detail.includes('supervisor is not running') ? 'stopped'
      : hosting ? hostingState : 'unreachable';
    if (!desktopTransport && stopAwaitingConfirmation && hostingState === 'stopped') {
      stopAwaitingConfirmation = false;
      feedback('services-message', t('Background services stopped for this session.'), 'ok');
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
  feedback(message, `${copy.pending || t('Saving service changes…')} ${t('Other service changes are temporarily unavailable until this finishes.')}`);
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
      feedback(message, t('Stop request accepted. Waiting for the supervisor to confirm that services stopped.'));
    } else if (command === 'start_hosting') {
      const current = await invoke('supervisor_status');
      stopAwaitingConfirmation = false;
      stopConnectionError = '';
      hostingState = current ? 'running' : 'stopped';
      showHosting(current);
    }
    if (copy.success && command !== 'stop_hosting') feedback(message, copy.success, copy.successClass ?? 'ok');
  } catch (error) {
    if (error?.code === 'stale_auth') staleAuth = true;
    const detail = errorDetail(error);
    failureText = copy.failurePrefix && detail ? `${copy.failurePrefix}: ${detail}` : detail || copy.failurePrefix || t('Action failed.');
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
        ? hosting?.remote ? t('The refreshed status shows {url}.', { url: hosting.remote.public_url }) : t('The refreshed status shows no configured public server.')
        : t('Pack could not confirm the current route; the last displayed status may be out of date.');
      feedback(message, `${failureText} ${t('The route may have changed partly.')} ${observed}`, 'bad');
    }
  }
  return succeeded;
}
$('relay-toggle').addEventListener('click', ({ currentTarget }) => {
  if (!hosting) return;
  const enabling = !hosting.relay_enabled;
  hostAction('relay', currentTarget, 'services-message', 'set_relay', { enabled: enabling }, {
    pending: enabling ? t('Resuming CollieSocket…') : t('Pausing CollieSocket…'),
    success: enabling
      ? (hosting.enrolled ? t('CollieSocket resumed.') : t('CollieSocket is ready to start once a device is paired.'))
      : t('CollieSocket paused. Push servers and other services stay running.'),
    failurePrefix: enabling ? t('Could not resume CollieSocket') : t('Could not pause CollieSocket')
  });
});
$('local-toggle').addEventListener('click', ({ currentTarget }) => {
  if (!hosting) return;
  const enabling = !hosting.local_provider_enabled;
  hostAction('local', currentTarget, 'kup-message', 'set_local_provider', { enabled: enabling }, {
    pending: enabling ? t('Starting local KDE push server…') : t('Stopping local KDE push server…'),
    success: enabling ? t('Local KDE push server turned on.') : t('Local KDE push server turned off.'),
    failurePrefix: enabling ? t('Could not start the local KDE push server') : t('Could not stop the local KDE push server')
  });
});
$('start-stop').addEventListener('click', async ({ currentTarget }) => {
  if (pendingActions.size || kupBusy) return;
  const stopping = !!hosting && !stopConnectionError;
  if (stopConnectionError) {
    const confirmed = await confirmAction({
      title: t('Start background services'), confirmLabel: t('Start background services'), trigger: currentTarget,
      guard: () => !!stopConnectionError,
      paragraphs: [t('Pack could not confirm that services stopped. Starting them uses your saved settings, including any public access you enabled.')]
    });
    if (!confirmed || !stopConnectionError) return;
  } else if (stopping) {
    const supervisorPid = hosting?.supervisor_pid;
    const confirmed = await confirmAction({
      title: t('Stop background services for this session?'),
      confirmLabel: t('Stop services'), trigger: currentTarget,
      guard: () => !!hosting && hosting.supervisor_pid === supervisorPid,
      paragraphs: [
        desktopTransport
          ? t('This stops CollieSocket, any running Collie Whistle push servers, Pack-managed tunnels, and Collie Barkup and the system tray icon.')
          : t('This stops CollieSocket, any running Collie Whistle push servers, and Pack-managed tunnels for this session.'),
        desktopTransport
          ? t('Your saved settings and paired devices stay in place. Background services will start again if you select Start background services, reopen Collie Pack, or log in with start at login enabled.')
          : t('Your saved settings and paired devices stay in place. Services stay stopped in this web UI until you select Start background services or run a collie-pack-headless command (or your system service starts them).')
      ]
    });
    if (!confirmed) return;
    const current = await refreshHosting({ force: true });
    if (current !== 'ok' || !hosting || hosting.supervisor_pid !== supervisorPid) {
      feedback('services-message', current === 'ok'
        ? t('Background service state changed while the question was open. Review the current status before stopping services; no stop request was sent.')
        : t('Pack could not confirm the current background service state. No stop request was sent; check the status and try again.'), 'bad');
      if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
      return;
    }
  }
  await hostAction('lifecycle', currentTarget, 'services-message', stopping ? 'stop_hosting' : 'start_hosting', undefined, {
    pending: stopping ? t('Stopping background services…') : t('Starting background services…'),
    success: stopping
      ? desktopTransport ? t('Background services stopped for this session. Reopening Collie Pack or logging in with start at login enabled will start them again.') : t('Background services stopped for this session.')
      : t('Background services started.'),
    failurePrefix: stopping ? t('Could not stop background services') : t('Could not start background services')
  });
  if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
});

let kup;
let kupBusy = false;
let kupPoll = false;
function providerText(details, { isOurs = false } = {}) {
  if (isOurs) return t('Collie Pack (Ntfy · http://127.0.0.1:18080)');
  if (!details?.provider) return t('No provider selected');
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
  const text = k.state === 'not_running' ? t('KUnifiedPush is not running. Enable Push notifications in KDE System Settings.')
    : k.state === 'error' ? t('Could not read KDE push settings.')
    : providerText(k.current, { isOurs: k.state === 'ours' });
  say($('kup-text'), text, unavailable ? 'bad' : k.state === 'ours' ? 'ok' : '');
  $('kup-switch').hidden = unavailable || k.state === 'ours' || !!k.saved;
  $('kup-restore').hidden = !k.saved;
  $('kup-saved').hidden = !k.saved;
  $('kup-saved').textContent = k.saved
    ? (k.saved.provider ? t('Saved KDE provider: {provider}', { provider: providerText(k.saved) }) : t('Saved KDE setting: No provider selected'))
    : '';
  $('kup-restore').textContent = k.saved?.url ? t('Restore {url}', { url: k.saved.url }) : t('Restore previous provider');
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
  feedback('kup-message', command === 'kup_restore' ? t('Restoring previous KDE provider…') : t('Switching KDE to Pack…'));
  syncHostControls();
  try {
    const result = await invoke(command, args);
    showKup(result);
    if (result.message) feedback('kup-message', result.message, 'bad');
    else if (result.state === 'not_running') feedback('kup-message', t('KUnifiedPush is not running. Enable Push notifications in KDE System Settings.'), 'bad');
    else feedback('kup-message', command === 'kup_restore'
      ? t('Previous KDE provider restored and Pack’s local server turned off.')
      : t('KDE switched to Pack’s local push server. KDE apps will reconnect automatically.'), 'ok');
  } catch (e) {
    feedback('kup-message', t('Could not update KDE push settings: {error}', { error: errorDetail(e) }), 'bad');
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
    const saidAgo = (unix) => secondsAgo(Date.now() / 1000 - unix);
    if (b.error) {
      const age = prior && saidAgo(prior.reported_at_unix);
      const session = b.last_answered_this_session ? t('earlier in this session') : t('an earlier session');
      const priorText = prior
        ? ` ${t('The last answered desktop response was from {session} ({age}); current permission is unknown.', { session, age })}` : '';
      say($('bg-text'), `${t('Could not request start-at-login permission from your desktop: {error}.', { error: b.error })}${priorText}`, 'bad');
    } else if (outcome?.kind === 'answered' && outcome.autostart) {
      say($('bg-text'), t('Last desktop response (this session): start at login allowed. Your desktop’s autostart settings hold the live setting.'), 'ok');
    } else if (outcome?.kind === 'answered' && outcome.background) {
      say($('bg-text'), t('Last desktop response (this session): background running allowed, start at login off. Check your desktop’s autostart settings to change it.'));
    } else if (outcome?.kind === 'answered') {
      say($('bg-text'), t('Last desktop response (this session): start at login not allowed. Check your desktop’s autostart settings to change it.'));
    } else if (outcome?.kind === 'cancelled') {
      say($('bg-text'), t('Start-at-login prompt was dismissed. Check your desktop’s autostart settings to verify or change current permission.'));
    } else if (outcome?.kind === 'failed') {
      say($('bg-text'), t('Your desktop did not complete the start-at-login request. Try again or check your desktop’s autostart settings.'), 'bad');
    } else if (prior) {
      const age = saidAgo(prior.reported_at_unix);
      const report = prior.autostart
        ? t('start at login allowed')
        : prior.background ? t('background running allowed, start at login off') : t('start at login not allowed');
      say($('bg-text'), t('Last desktop response from an earlier session ({age}): {report}. Current permission is unknown; check your desktop’s autostart settings or request start at login again.', { age, report }));
      if (b.history_error) $('bg-text').textContent += ` ${t('The latest result could not be saved: {error}', { error: b.history_error })}`;
    } else if (b.asked) {
      say($('bg-text'), t('Pack cannot read current start-at-login permission from your desktop. Check your desktop’s autostart settings, or request start at login again.'));
    } else {
      say($('bg-text'), t('Waiting for your desktop’s response to the first-run start-at-login request…'));
    }
    if (b.history_error && outcome?.kind === 'answered') $('bg-text').textContent += ` ${t('The desktop response was received, but Pack could not save its history: {error}', { error: b.history_error })}`;
    if (b.flag_error) $('bg-text').textContent += ` ${b.flag_error}`;
    $('bg-ask').textContent = b.asked ? t('Request start at login again') : t('Request start at login');
  } catch {
    say($('bg-text'), t('Desktop start-at-login settings are unavailable in this environment.'), 'bad');
  }
}
$('bg-ask').addEventListener('click', async ({ currentTarget }) => {
  currentTarget.disabled = true;
  say($('bg-text'), t('Requesting start-at-login permission from your desktop…'));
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
  } catch (e) { $('tuns-key').textContent = t('Could not load Pack’s SSH public key: {error}', { error: errorDetail(e) }); }
  finally { tunsKeyLoading = false; }
}
function updateCloudflareTokenHint() {
  const keepingSavedToken = editingRoute && hosting?.remote?.route?.kind === 'cloudflare';
  $('cf-token-note').textContent = keepingSavedToken
    ? t('Leave blank to keep the saved tunnel token.')
    : t('Paste the tunnel token from Cloudflare so Pack can connect.');
  $('cf-token').placeholder = keepingSavedToken ? t('Saved token (leave blank to keep)') : '';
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
      ? [t('Managed by Tailscale on this computer'), '']
      : [t('Managed by your proxy or server'), ''];
  }
  if (r.tunnel.state === 'running') return [t('Connector running'), ''];
  if (r.tunnel.last_exit && r.tunnel.last_exit !== 'stopped') {
    return [t('Reconnecting ({lastExit}) — check credentials and local logs', { lastExit: r.tunnel.last_exit }), 'bad'];
  }
  return [t('Starting connector…'), ''];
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
      ? t('This server and other servers allowed by CollieSocket')
      : t('This public server only (requires up=1)');
    say($('remote-provider'), ...sidecarText(r.provider));
    say($('remote-tunnel'), ...tunnelText(r));
    feedback('remote-start-error', r.active === false
      ? `${r.start_error || t('The saved route services are not running.')} ${t('Find the supervisor log for details.')}` : '');
    $('remote-check').disabled = r.active === false;
    $('remote-clear').dataset.routeIdentity = identity || '';
  }
  $('remote-current').hidden = !r || editingRoute;
  $('remote-form').hidden = !online || (!!r && !editingRoute);
  $('remote-cancel').hidden = !r;
  $('remote-save').textContent = r ? t('Save public server settings') : t('Enable public server');
  if (!online) {
    remoteMsgAuto = true;
    const msg = hostingState === 'loading' ? t('Checking background services…')
      : hostingState === 'auth_required' ? t('Sign in with your web session token to configure public access.')
      : hostingState === 'auth_rejected' ? t('Your session token was rejected. Sign in again to configure public access.')
      : hostingState === 'unreachable' ? t('Could not reach the Collie Pack web server. Check that collie-pack-headless web is still running.')
      : t('Start background services in Overview to configure public access.');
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
  feedback('remote-msg', t('Saving public access settings… Other service changes are temporarily unavailable until this finishes.'));
  try {
    const st = await invoke('set_route', { route, cloudflareToken, endpointPolicy });
    $('cf-token').value = '';
    editingRoute = false;
    hostingState = 'running';
    showHosting(st);
    feedback('remote-msg', wasConfigured
      ? t('Settings saved. Check the public URL. If it changed, update ntfy on your phone.')
      : t('Public server enabled. Check the public URL before setting up ntfy on your phone.'), 'ok');
    if (view === 'setup' && !$('setup-recovery').hidden) $('setup-recovery').focus();
    else $(view === 'setup' ? 'setup-pushes-title' : 'remote-title').focus();
  } catch (e) {
    feedback('remote-msg', t('Could not save public access settings: {error}', { error: errorDetail(e) }), 'bad');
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
    feedback('remote-check-msg', t('This supervisor does not report a current route identity. Refresh the page or restart Pack, then retry the check.'), 'bad');
    return;
  }
  currentTarget.disabled = true;
  const url = shownRemoteUrl;
  const sequence = ++remoteCheckSeq;
  const measuredIdentity = routeIdentity(hosting.remote);
  feedback('remote-check-msg', t('Checking the route health response and anonymous subscription response…'));
  try {
    const check = await invoke('check_route');
    const identityMatches = sameRouteIdentity(check.route_identity, measuredIdentity) && sameRouteIdentity(routeIdentity(hosting?.remote), measuredIdentity);
    if (sequence === remoteCheckSeq && url === shownRemoteUrl && identityMatches && !check.superseded) {
      feedback('remote-check-msg', `${check.detail} ${t('Phone delivery is separate; use Test my push in Collie IM.')}`, check.reachable && check.subscribers_need_token ? 'ok' : 'bad');
    } else if (sequence === remoteCheckSeq) feedback('remote-check-msg', t('The route changed while this check was running. Check the current route again.'), 'bad');
  } catch (e) {
    if (sequence === remoteCheckSeq && url === shownRemoteUrl) {
      feedback('remote-check-msg', t('Could not complete the external check: {error}', { error: errorDetail(e) }), 'bad');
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
    feedback('remote-msg', t('Pack cannot confirm the current route identity. Refresh the page or restart Pack before turning off this route; no change was sent.'), 'bad');
    return;
  }
  const identityAtConfirm = routeIdentity(remote);
  const routeKindAtConfirm = remote.route.kind;
  let paragraph;
  if (routeKindAtConfirm === 'cloudflare') {
    paragraph = t('This stops Pack’s public push server and Cloudflare tunnel, and deletes the saved Cloudflare tunnel token. Pack keeps your subscriber password so you can re-enable public access later.');
  } else if (routeKindAtConfirm === 'tuns') {
    paragraph = t('This stops Pack’s public push server and tuns.sh tunnel. Pack keeps its SSH key and your subscriber password so you can re-enable public access later.');
  } else {
    paragraph = t('This stops Pack’s public push server on this computer (port 18081) and forgets this route. Pack keeps your subscriber password. Stop or change your external tunnel or proxy separately.');
  }
  const impact = remote.endpoint_policy === 'self_hosted_only'
    ? t('CollieSocket will restart using its default allowed push servers. Phones using {url} in ntfy will stop receiving push notifications until switched to another reachable push server.', { url: remote.public_url })
    : t('Phones using {url} in ntfy will stop receiving push notifications until switched to another reachable push server.', { url: remote.public_url });
  const confirmed = await confirmAction({
    title: t('Turn off public push server?'), confirmLabel: t('Turn off public server'), trigger: currentTarget,
    paragraphs: [paragraph,
      t('Saved route identity: supervisor {supervisorPid}, instance {supervisorInstance}, revision {routeRevision}.', { supervisorPid: identityAtConfirm.supervisor_pid, supervisorInstance: identityAtConfirm.supervisor_instance || t('unavailable'), routeRevision: identityAtConfirm.route_revision || t('unavailable') }),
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
      ? t('Public server settings changed while the question was open. Review the current server before turning it off; no change was sent.')
      : t('Pack could not confirm the current public server settings. No change was sent; check the status and try again.'), 'bad');
    if (!currentTarget.hidden && !currentTarget.disabled) currentTarget.focus();
    return;
  }
  if (!(await retirePairingBeforeRouteMutation())) return;
  remoteMsgAuto = false;
  const ok = await hostAction('route', currentTarget, 'remote-msg', 'clear_route', { expectedIdentity: identityAtConfirm }, {
    pending: t('Turning off public push server…'),
    failurePrefix: t('Could not turn off the public push server'),
    failureAfterRefresh: true
  });
  if (ok) {
    $('allow-external').checked = false;
    const success = routeKindAtConfirm === 'cloudflare'
      ? t('Public server turned off and saved Cloudflare token deleted. If your phone used this server, choose another reachable server in ntfy.')
      : routeKindAtConfirm === 'tuns'
        ? t('Public server turned off. If your phone used this server, choose another reachable server in ntfy.')
        : t('Public server turned off. If your phone used this server, choose another reachable server in ntfy, and manage your external tunnel or proxy separately.');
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
  $('phone-password-show').textContent = t('Show');
  $('phone-password-show').setAttribute('aria-label', t('Show subscriber password'));
  $('setup-ntfy-password').textContent = '••••••';
  $('setup-password-show').textContent = t('Show');
  $('setup-password-show').setAttribute('aria-label', t('Show subscriber password'));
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
      currentTarget.textContent = t('Hide');
      currentTarget.setAttribute('aria-label', t('Hide subscriber password'));
    }
  } catch (e) {
    remoteMsgAuto = false;
    feedback(view === 'setup' ? 'setup-ntfy-msg' : 'remote-msg', t('Could not read the subscriber password: {error}', { error: errorDetail(e) }), 'bad');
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
  try { await navigator.clipboard.writeText(value); feedback('setup-ntfy-msg', t('Server URL copied.'), 'ok'); }
  catch { feedback('setup-ntfy-msg', t('Copy is unavailable. Select and copy the server URL shown above.')); }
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

// Codes with a lot of data are too fine to scan at the size that fits beside the text.
const largeQr = $('qr-dialog');
let largeQrSource = null;
function syncLargeQr() {
  if (!largeQrSource) return;
  // The code was hidden, expired or finished underneath.
  if (!largeQrSource.getClientRects().length || !largeQrSource.hasChildNodes()) return largeQr.close();
  const copy = $('qr-large');
  if (copy.innerHTML === largeQrSource.innerHTML) return;
  copy.setAttribute('viewBox', largeQrSource.getAttribute('viewBox'));
  copy.setAttribute('aria-label', largeQrSource.getAttribute('aria-label'));
  copy.innerHTML = largeQrSource.innerHTML;
}
function openLargeQr(svg) {
  largeQrSource = svg;
  largeQr.showModal();
  syncLargeQr();
}
largeQr.addEventListener('close', () => {
  largeQrSource = null;
  $('qr-large').replaceChildren();
});
largeQr.addEventListener('click', () => largeQr.close());
setInterval(syncLargeQr, 500);
for (const svg of document.querySelectorAll('.phone-link svg')) {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'secondary qr-enlarge';
  button.textContent = packText.pairing.enlarge;
  button.addEventListener('click', () => openLargeQr(svg));
  svg.addEventListener('click', () => openLargeQr(svg));
  svg.after(button);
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
    if (session === mirrorSession) $('mirror-status').textContent = t('No private network found. Connect to Wi-Fi, then close and reopen this window.');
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
    $('mirror-status').textContent = t('Scan with Collie IM to send its linking QR to this computer.');
    $('mirror-qr').setAttribute('aria-label', t('Scan with Collie IM'));
    drawPairingQr(offer.qr.size, offer.qr.path, $('mirror-qr'));
    $('mirror-box').hidden = false;
    await pollMirror(session);
  } catch {
    if (session === mirrorSession) void prepareMirror(t('Couldn’t open a private connection. Check your network and try again.'));
  }
});

async function pollMirror(session) {
  const seconds = Math.ceil((session.until - performance.now()) / 1000);
  if (seconds <= 0 && !session.id) return prepareMirror(t('The code expired. Start again for a new code.'));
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
        if (!(remaining > 0)) return prepareMirror(t('The code expired. Start again for a new code.'));
        $('mirror-box').hidden = false;
        $('mirror-time').textContent = remaining + 's';
        $('mirror-status').textContent = t('Check that Collie shows {check}. If it matches, open Linked devices in Molly or Signal and scan below. Then return to Collie to finish.', { check: qr.check });
        $('mirror-qr').setAttribute('aria-label', t('Scan with your primary app'));
        drawPairingQr(qr.size, qr.path, $('mirror-qr'));
      }
    } catch {
      if (session === mirrorSession) void prepareMirror(t('Connection closed. Start again for a new code.'));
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
  $('molly-qr-show').textContent = t('Show Molly QR');
}
function mollyStatusText(status) {
  if (!status?.molly_origin) return t('Molly notifications off');
  if (status.molly_incomplete) return t('Some Molly registrations are outside the saved settings. Check the server, then turn off and resume Molly notifications without importing again.');
  if (!status.relay_enabled) return t('Molly settings saved. Resume CollieSocket to receive notifications.');
  if (!status.colliesocket?.responding) return t('Molly settings saved. Waiting for CollieSocket.');
  return `${t('Molly notifications on')} · ` + status.molly_origin;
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
  $('molly-toggle').textContent = active ? t('Turn off Molly notifications') : t('Resume Molly notifications');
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
    $('molly-qr-show').textContent = t('Hide Molly QR');
    feedback('molly-message', '');
  } catch { if (current()) feedback('molly-message', t('Couldn’t create the Molly QR code. Check that CollieSocket is running.'), 'bad'); }
});
async function saveMolly(trigger, importing) {
  if (!desktopTransport || trigger.disabled) return;
  const origin = !importing && hosting.molly_origin ? null : $('molly-origin').value.trim();
  const parameters = importing ? $('molly-input').value.trim() : null;
  $('molly-input').value = '';
  updatePairingControls();
  const account = parameters?.split(' ')[2];
  if (importing && (!/^connection add [a-f0-9-]{36} [0-9]+ [^ ]+ https:\/\/[^ ]+$/.test(parameters))) {
    feedback('molly-message', t('Paste the complete connection add line from Molly.'), 'bad');
    return;
  }
  if (origin && !/^https:\/\/[a-z0-9.-]+(:[0-9]+)?\/?$/.test(origin)) {
    feedback('molly-message', t('Enter the HTTPS server URL without a topic, password or query.'), 'bad');
    return;
  }
  const replace = importing && (hosting.devices || []).some(d => d.mode === 'molly_primary' && d.account_id === account);
  const title = replace ? t('Replace Molly registration?') : origin ? t('Enable Molly notifications?') : t('Turn off Molly notifications?');
  const paragraphs = origin ? [
    (account ? `${t('Account ending in {id}.', { id: account.slice(-8) })} ` : '')
      + t('Molly will receive unencrypted notifications without message text through {origin}. Only current accounts and this server will be allowed.', { origin }),
    replace ? t('Linked Collie devices on this account will stop receiving notifications. Pair them again after replacing Molly.') : t('Collie notifications stay encrypted.')
  ] : [t('CollieSocket will stop sending notifications to Molly. Linked Collie devices will still receive encrypted notifications.')];
  const fingerprint = routeFingerprint();
  if (!await confirmAction({title, paragraphs, trigger, confirmLabel: replace ? t('Replace registration') : origin ? t('Enable notifications') : t('Turn off notifications'),
    guard: () => view === 'enroll' && !!hosting && routeFingerprint() === fingerprint && !pairingSession && !pendingActions.size})) return;
  pendingActions.add('molly');
  hostingStateEpoch++;
  syncHostControls();
  feedback('molly-message', t('Saving Molly settings…'));
  try {
    const result = await invoke('set_molly', {origin, parameters, replace});
    clearMolly();
    showHosting(result.status);
    feedback('molly-message', result.provider_accepted === false ? t('Registered, but the server did not accept the test notification. Check your push server.')
      : '', result.provider_accepted === false ? 'bad' : 'ok');
  } catch (error) {
    feedback('molly-message', typeof error === 'string' ? error : t('Check Accounts & devices and try again.'), 'bad');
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
  const text = hostingState === 'loading' ? t('Checking background services…')
    : hostingState === 'auth_required' ? t('Sign in with your web session token to pair a phone.')
    : hostingState === 'auth_rejected' ? t('Your session token was rejected. Sign in again to pair a phone.')
    : hostingState === 'unreachable' ? t('Could not reach the Collie Pack web server. Check that collie-pack-headless web is running.')
    : !hosting ? t('Start background services in Overview to pair a phone.')
    : !canUseExternal && !managedPushReady ? t('Waiting for Pack’s public push server to become ready. Check Collie Whistle & public access before pairing.')
    : hosting.molly_origin && !selectedAccount ? t('To add a new Collie account, turn off Molly notifications first in Accounts & devices. You can resume them after pairing.')
    : hosting.molly_origin ? t('Use {url} in your distributor.', { url: hosting.molly_origin })
    : !canUseExternal ? t('Configure ntfy or Collie Fetch on your phone with Pack’s server below, then pair.')
    : managedPushReady ? t('Use Pack’s push server below (with ntfy or Collie Fetch) or any UnifiedPush distributor (ntfy, Sunup, Cheogram, Collie Fetch) on your phone.')
    : t('Install a UnifiedPush distributor on your phone (such as ntfy, Sunup, Cheogram, or Collie Fetch), then pair below. No tunnel is required.');
  say($('pair-readiness'), text, hostingState === 'auth_rejected' || hostingState === 'unreachable' ? 'bad' : '');
  $('pair-provider-setup').hidden = !managedPushReady;
  $('pair-push-origin').textContent = managedPushReady ? remote.public_url : '';
  const linked = !!selectedAccount;
  const eligible = linked ? !!eligibleAccounts(hosting).get(selectedAccount) : !hosting?.molly_origin;
  const label = accountLabels(hosting?.devices || []).get(selectedAccount);
  $('collie-link-help').hidden = !linked || !eligible;
  $('pair-intro').textContent = linked
    ? eligible ? t('Keep your primary app. After linking Collie IM to {label}, scan this computer’s QR in Collie to enable encrypted notifications.', { label })
      : t('CollieSocket couldn’t verify this pairing. Go back to Accounts & devices and check the account.')
    : t('Scan with your primary phone. This links CollieSocket on this computer to your Signal account as a device. Only pair a computer you trust.');
  const sameTarget = pairingAccount === selectedAccount;
  if (!sameTarget && pairingSession) {
    $('pair-other').textContent = $('pair-msg').classList.contains('bad')
      ? $('pair-msg').textContent
      : t('A QR for a different pairing is still open. Creating a code here will cancel that QR.');
  }
  $('pair-feedback').hidden = !sameTarget;
  $('pair-other').hidden = sameTarget || !pairingSession;
  const renew = sameTarget && pairingSession;
  $('pair-new').textContent = linked ? (renew ? t('New linked-device QR') : t('Show linked-device QR'))
    : (renew ? t('New account QR') : t('Show account QR'));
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
  const transportVersion = transport.collie_pairing_transport;
  if (transportVersion !== 2 && transportVersion !== 3) return payload;
  const {
    offer,
    signal_provisioning_uuid: address,
    bridge_device_id: device,
    account_tag: accountTag,
    submit_url: submit
  } = transport;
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
  header[0] = transportVersion;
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
    if (transportVersion === 3) {
      if (typeof accountTag !== 'string' || !/^[A-Za-z0-9_-]{22}$/.test(accountTag)) invalid();
      bytes.push(...key(accountTag, 16));
    } else if (accountTag !== undefined) {
      invalid();
    }
  } else {
    if (device !== undefined || transport.signal_bridge_submit !== undefined || accountTag !== undefined ||
        typeof address !== 'string' || !/^[A-Za-z0-9_=-]{1,64}$/.test(address)) invalid();
    field(address);
  }
  field(offer.host_label);
  if (origin !== undefined) field(origin, true);
  if (submit !== undefined) field(submit, true);
  const compact = `collie-pair-${transportVersion}:` + base64url(bytes);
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
    title: t('Copy pairing offer?'), trigger: currentTarget, confirmLabel: t('Copy offer'), guard: current,
    paragraphs: [t('Paste only into Collie IM’s UnifiedPush setup on a device you trust. Anyone with this offer can try to pair before it expires.'),
      t('Clipboard history and synced devices may keep a copy.')]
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
    if (current()) feedback('pair-copy-status', t('Offer copied. Paste it in Collie IM, then clear your clipboard.'), 'ok');
  } catch {
    if (current()) feedback('pair-copy-status', verified ? t('Couldn’t copy the offer. Allow clipboard access or scan the QR code.') : t('Couldn’t verify this offer. Check the current QR and try again.'), 'bad');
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
const pairingErrorAlias = { queue_full: 'capacity_exceeded', signal_protocol_error: 'signal_unavailable' };
for (const code of ['epoch_conflict', 'idempotency_conflict', 'invalid_enrollment', 'invalid_offer', 'invalid_envelope',
  'invalid_json', 'invalid_key', 'unsupported_version', 'unsupported_intent', 'capability_required', 'encryption_required']) {
  pairingErrorAlias[code] = 'invalid_request';
}
function pairingErrorText(error, fallback) {
  const code = typeof error === 'string' ? error : error?.message;
  if (pairingAccount && ['invalid_enrollment', 'account_mismatch', 'wrong_account'].includes(code)) return linkedAccountAdvice;
  if (code === 'account_not_eligible') return t('The selected Signal account is no longer eligible. Choose an active encrypted account and try again.');
  const shared = pairingErrorAlias[code] || code;
  return Object.hasOwn(packText.pairing_error, shared) ? packText.pairing_error[shared] : fallback;
}
function signalUnavailableText(code) {
  return code === 'bridge_unavailable' ? packText.pairing.bridge_unavailable : packText.pairing.signal_unavailable;
}
const linkedAccountAdvice = t('Check that this device is linked to the selected Signal account. For a different account, choose Add account and scan with its primary phone.');
function pairingRejectedText(code) {
  if (pairingAccount && ['invalid_enrollment', 'account_mismatch', 'wrong_account'].includes(code)) return linkedAccountAdvice;
  const fix = Object.hasOwn(packText.pairing_rejected, code) ? packText.pairing_rejected[code] : packText.pairing_rejected.other;
  return `${packText.pairing.rejected} ${fix}`;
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
      feedback('pair-msg', packText.pairing.signal_stopped, 'bad');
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
  feedback('pair-msg', t('Creating a single-use QR (valid for 5 minutes)…'));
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
    if (!status) throw new Error(t('Background services stopped while preparing the pairing offer.'));
    hosting = status;
    hostingState = 'running';
    showHosting(status);
    if (selectedAccountId && !eligibleAccounts(status).get(selectedAccountId)) {
      throw new Error('account_not_eligible');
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
    $('pair-host').textContent = selectedAccountId ? t('Linked device') : t('Primary phone');
    $('pair-provider').textContent = offer.provider_origin ? ` · ${offer.provider_origin}` : '';
    $('pair-box').hidden = false;
    $('pair-route-help').hidden = false;
    const confirmLabel = intent === 'add_receiver' ? t('Add device') : t('Pair');
    feedback('pair-msg', t('In Collie IM, open Settings → Notifications → Delivery service → UnifiedPush → Configure UnifiedPush → CollieSocket or MollySocket. Scan this QR code or choose “Copy pairing offer” below and paste it in Collie IM, then tap {confirmLabel}. Keep the code private.', { confirmLabel }), 'ok');
    pairingSignal = { offer_seq: detail.signal?.offer_seq || 0, rejected_seq: detail.signal?.rejected_seq || 0, error: null };
    pairingFinishWaits = 0;
    $('pair-route-help').textContent = detail.transport === 'signal'
      ? t('Collie IM sends the pairing request through Signal, so your phone and this computer don’t need to share a network. If Collie IM can’t send it, use Share pairing request in Collie IM and paste it below.')
      : detail.signal_error ? signalUnavailableText(detail.signal_error)
      : transport.submit_url
        ? t('If Collie IM can’t connect automatically (for example due to a firewall or different network), use Share pairing request in Collie IM and paste it below.')
        : t('Automatic local delivery is unavailable. Use Share pairing request in Collie IM and paste the request below.');
    updatePairingClock();
  } catch (error) {
    feedback('pair-msg', pairingErrorText(error, t('Pack could not confirm whether it created a QR. Check Accounts & devices before creating another offer; an unclaimed QR expires after five minutes.')), 'bad');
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
  const result = pasted ? t('Pairing request accepted. Check Collie IM on your phone to confirm.')
    : pairingSession?.intent === 'add_receiver' ? t('Linked device paired.') : t('Phone paired.');
  const status = ['encrypted_v3', 'encrypted_v4'].includes(device?.mode)
    ? `${modeText(device)} · ${device.endpoint_origin || t('Push server unverified')}.`
    : t('Device details could not be verified yet—check Accounts & devices.');
  const saveWarning = warning ? t('Pack could not save the pairing status here. Check Accounts & devices.') : '';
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
        : state === 'cancelled' ? t('This QR was cancelled. Create a new QR when you’re ready to pair.')
        : state === 'superseded' ? t('This QR was replaced by a newer one. Scan the current QR or create a new one.')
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
  feedback('pair-msg', t('Cancelling the active QR before changing its push server…'));
  feedback('remote-msg', t('Cancelling the active QR before changing the push server…'));
  try {
    const result = await invoke('pairing_cancel', { sessionId: session.session_id });
    if (result?.state === 'consumed') {
      // A phone paired against the current route just before the cancel: keep that route.
      if (pairingSession === session) showPaired(result.enrollment);
      pairingBoundRouteFingerprint = null;
      feedback('remote-msg', t('A device paired with the active QR just before the push server change, so Pack did not send the change. Check Authorized devices, then change the push server again if needed.'), 'bad');
      return false;
    }
    if (pairingSession === session) retirePairing();
    pairingBoundRouteFingerprint = null;
    feedback('pair-msg', t('The active QR was cancelled before the push server change. Create a new QR after the route is ready.'));
    feedback('remote-msg', t('The active QR was cancelled before the push server change. Create a new QR after the route is ready.'));
    return true;
  } catch (error) {
    const message = t('Pack could not confirm that the active QR was cancelled, so the route change was not sent. The QR may still work until it expires. Check Authorized devices and try again. {error}', { error: errorDetail(error) });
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
      feedback('pair-msg', t('The saved push server changed in another Pack client. The old QR was cancelled; create a new QR after checking the current route.'));
    } else if (result.state === 'consumed') {
      feedback('pair-msg', t('The push server changed while this QR was active. A pairing request may already have completed; check Accounts & devices before pairing again.'), 'bad');
    } else {
      feedback('pair-msg', t('The saved push server changed in another Pack client. The old QR is no longer shown; check Accounts & devices before creating another one.'));
    }
  } catch (error) {
    feedback('pair-msg', t('The saved push server changed in another Pack client. Pack hid the old QR but could not verify its state. Check Accounts & devices before creating another QR. {error}', { error: errorDetail(error) }), 'bad');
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
      feedback('pair-msg', t('Pairing cancelled. This QR can no longer be used.'));
    }
  } catch (error) {
    // Only a new status request may restore copying after an uncertain cancel.
    if (pairingSignal && pairingPayload) pairingSignal.pendingCopy = pairingPayload;
    pairingPayload = null;
    $('pair-copy').hidden = true;
    feedback('pair-copy-status', '');
    feedback('pair-msg', pairingErrorText(error, t('Pack could not confirm whether this QR was cancelled. It may remain usable until it expires. Check Accounts & devices before pairing again.')), 'bad');
  }
  finally { pairingBusy = false; updatePairingControls(); }
});
$('pair-request').addEventListener('input', ({ currentTarget }) => {
  pairingRequestBytes = currentTarget.value.length <= 11264 ? new TextEncoder().encode(currentTarget.value) : null;
  if (pairingRequestBytes?.length > 11264) pairingRequestBytes = null;
  feedback('pair-result', currentTarget.value && !pairingRequestBytes
    ? t('That text is too large to be a pairing request. Copy only the text from Share pairing request in Collie IM.') : '', 'bad');
  updatePairingControls();
});
$('pair-submit').addEventListener('click', async () => {
  if ($('pair-submit').disabled) return;
  let sessionId;
  try {
    sessionId = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(pairingRequestBytes))?.session_id;
  } catch {
    feedback('pair-result', t('That does not look like a pairing request from Collie IM. Copy the full text from Share pairing request and paste it here.'), 'bad');
    return;
  }
  if (!sessionId) {
    feedback('pair-result', t('That does not look like a pairing request from Collie IM. Copy the full text from Share pairing request and paste it here.'), 'bad');
    return;
  }
  if (sessionId !== pairingSession.session_id) {
    feedback('pair-result', t('This request is for a different QR. Scan the current QR in Collie IM and share the request again.'), 'bad');
    return;
  }
  pairingBusy = true;
  updatePairingControls();
  feedback('pair-result', t('Checking pairing request with CollieSocket…'));
  let bytes = '';
  for (const byte of pairingRequestBytes) bytes += String.fromCharCode(byte);
  try {
    const result = await invoke('pairing_submit', { requestBase64: btoa(bytes) });
    if (typeof result.receipt_json !== 'string') throw new Error(t('CollieSocket returned no pairing receipt.'));
    showPaired(result.enrollment, true, result.warning);
  } catch (error) {
    feedback('pair-result', pairingErrorText(error, t('Pack could not confirm the pairing request outcome. Check Accounts & devices before submitting it again.')), 'bad');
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
    updateBackupClock();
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
  void refreshRemotePhones();
}
setInterval(tick, 2000);
