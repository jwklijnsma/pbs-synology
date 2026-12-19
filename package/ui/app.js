/* PBS Agent for Synology - DSM web UI. Plain ES2017, no dependencies. */
'use strict';

const $ = (id) => document.getElementById(id);
const DAYS = [['mon', 'Mon'], ['tue', 'Tue'], ['wed', 'Wed'], ['thu', 'Thu'], ['fri', 'Fri'], ['sat', 'Sat'], ['sun', 'Sun']];
let cfg = null;          // last loaded config
let hasSecret = false;
let hostname = '';
let shares = [];
let synoToken = '';
let statusTimer = null;
let logTimer = null;
let lastStatus = null;
let encStatus = null;    // last key status from the daemon

function esc(v) {
  return String(v === undefined || v === null ? '' : v)
    .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
}

function toast(msg, ok) {
  const d = document.createElement('div');
  d.className = 'toast ' + (ok ? 'ok' : 'err');
  d.textContent = msg;
  $('toast').appendChild(d);
  setTimeout(() => d.remove(), ok ? 3500 : 8000);
}

function fmtBytes(n) {
  n = Number(n) || 0;
  const u = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return i === 0 ? n + ' B' : n.toFixed(n < 10 ? 1 : 0) + ' ' + u[i];
}
function fmtTime(t) { return t ? new Date(t).toLocaleString() : '–'; }
function fmtDur(a, b) {
  let s = Math.max(0, Math.round((new Date(b) - new Date(a)) / 1000));
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60); s %= 60;
  return h ? `${h}h ${m}m` : m ? `${m}m ${s}s` : `${s}s`;
}

/* ---------- DSM session ---------- */

async function getToken() {
  try {
    const t = window.parent && window.parent.SYNO && window.parent.SYNO.SDS.Session.SynoToken;
    if (t) return t;
  } catch (e) { /* cross-origin parent */ }
  try {
    const r = await fetch('/webman/login.cgi', { credentials: 'same-origin' });
    const j = await r.json();
    return j.SynoToken || '';
  } catch (e) {
    return '';
  }
}

class ApiError extends Error {}

async function api(request, retried) {
  if (!synoToken) synoToken = await getToken();
  let resp;
  try {
    resp = await fetch('api.cgi?SynoToken=' + encodeURIComponent(synoToken), {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-SYNO-TOKEN': synoToken },
      body: JSON.stringify(request),
    });
  } catch (e) {
    throw new ApiError('Network error: ' + e.message);
  }
  let data = null;
  try { data = await resp.json(); } catch (e) { /* not JSON */ }
  if (!data) throw new ApiError(`Unexpected answer (HTTP ${resp.status})`);
  if (data.type === 'access_denied') {
    // A stale token is the usual cause: fetch a new one once.
    if (!retried) {
      synoToken = '';
      return api(request, true);
    }
    showDenied(data.message);
    throw new ApiError(data.message);
  }
  if (data.type === 'error') throw new ApiError(data.message);
  return data;
}

function showDenied(msg) {
  document.querySelectorAll('.tab').forEach((t) => t.classList.remove('active'));
  const d = $('denied');
  d.classList.remove('hidden');
  d.innerHTML = 'Only DSM administrators can use PBS Agent.<br><span class="help">' + esc(msg) + '</span>';
}

/* ---------- Tabs ---------- */

function showTab(name) {
  document.querySelectorAll('nav a').forEach((a) => a.classList.toggle('active', a.dataset.tab === name));
  document.querySelectorAll('.tab').forEach((t) => t.classList.toggle('active', t.id === 'tab-' + name));
  clearInterval(logTimer);
  if (name === 'log') { loadLog(); logTimer = setInterval(() => { if ($('log-auto').checked) loadLog(); }, 5000); }
  if (name === 'snapshots' && $('snaps').dataset.loaded !== '1') loadSnapshots();
  if (name === 'overview') refreshStatus();
  if (name === 'encryption') loadEncryption();
}

/* ---------- Status ---------- */

function scheduleStatus(running) {
  clearTimeout(statusTimer);
  statusTimer = setTimeout(refreshStatus, running ? 2000 : 10000);
}

async function refreshStatus() {
  try {
    const s = await api({ cmd: 'get_status' });
    lastStatus = s;
    renderStatus(s);
    scheduleStatus(s.running);
  } catch (e) {
    $('st-text').textContent = e.message;
    $('st-dot').className = 'dot failed';
    scheduleStatus(false);
  }
}

function renderStatus(s) {
  $('hdr-info').textContent = `${s.hostname} · ${s.arch} · v${s.version}`;
  const last = s.last_run;
  let dot = 'idle', text = 'Idle';
  if (s.running) { dot = 'running'; text = (s.progress && s.progress.phase) || 'Backup running'; }
  else if (!s.configured) { dot = 'off'; text = 'Not configured'; }
  else if (last && last.outcome === 'failed') { dot = 'failed'; text = 'Last backup failed'; }
  else if (last && last.outcome === 'warning') { dot = 'warn'; text = 'Last backup completed with warnings'; }
  $('st-dot').className = 'dot ' + dot;
  $('st-text').textContent = text;

  const hints = [];
  if (s.config_error) hints.push('Setup: ' + s.config_error + '.');
  if (!s.running_as_root && cfg && cfg.backup.use_snapshot)
    hints.push('The agent runs as its own DSM user, so btrfs snapshots are not used and live files are read. Give the user <b>PBSAgent</b> read permission on every shared folder you back up.');
  $('setup-hint').innerHTML = hints.join('<br>');
  $('setup-hint').classList.toggle('hidden', hints.length === 0);

  $('st-server').textContent = s.server || '–';
  $('st-enc').textContent = s.encryption ? 'On (key ' + (s.key_fingerprint || '?') + ')' : 'Off';
  $('restore-note-plain').classList.toggle('hidden', !!s.encryption);
  $('restore-note-enc').classList.toggle('hidden', !s.encryption);
  $('st-schedule').textContent = s.schedule || '–';
  $('st-next').textContent = s.next_run ? fmtTime(s.next_run) : '–';
  $('st-last').innerHTML = last
    ? `${esc(fmtTime(last.started))} <span class="badge ${esc(last.outcome)}">${esc(last.outcome)}</span> <span class="muted">${esc(last.message)}</span>`
    : '–';
  $('st-success').textContent = s.last_success ? fmtTime(s.last_success.finished) : '–';

  $('btn-run').disabled = s.running || !s.configured;
  $('btn-cancel').disabled = !s.running;

  const p = s.progress;
  $('st-progress').classList.toggle('hidden', !s.running || !p);
  if (s.running && p) {
    const st = p.stats || {};
    $('pr-archive').textContent = p.current_archive || '–';
    $('pr-path').textContent = p.current_path || '–';
    $('pr-path').title = p.current_path || '';
    $('pr-files').textContent = `${st.files || 0} files, ${st.dirs || 0} folders` + (st.errors ? `, ${st.errors} errors` : '');
    $('pr-total').textContent = fmtBytes(st.total_bytes);
    $('pr-upload').textContent = `${fmtBytes(st.uploaded_bytes)} (${fmtBytes(st.new_bytes)} new data)`;
    $('pr-reused').textContent = fmtBytes(st.reused_bytes);
  }

  const rows = (s.history || []).map((r) => {
    const st = r.stats || {};
    return `<tr><td>${esc(fmtTime(r.started))}</td><td>${esc(fmtDur(r.started, r.finished))}</td>` +
      `<td>${esc(r.trigger)}</td><td><span class="badge ${esc(r.outcome)}">${esc(r.outcome)}</span></td>` +
      `<td>${esc(st.files || 0)}</td><td>${esc(fmtBytes(st.total_bytes))}</td><td>${esc(fmtBytes(st.uploaded_bytes))}</td>` +
      `<td class="msg">${esc(r.message)}${r.snapshot ? '<br><span class="muted">' + esc(r.snapshot) + '</span>' : ''}</td></tr>`;
  });
  $('history').innerHTML = rows.length ? rows.join('') : '<tr><td colspan="8" class="muted">No backups yet.</td></tr>';
}

/* ---------- Config ---------- */

async function loadConfig() {
  const r = await api({ cmd: 'get_config' });
  cfg = r.config;
  hasSecret = r.has_secret;
  hostname = r.hostname;
  fillForms();
}

function fillForms() {
  const s = cfg.server, b = cfg.backup, c = cfg.schedule;
  $('s-host').value = s.host; $('s-port').value = s.port || 8007; $('s-datastore').value = s.datastore;
  $('s-namespace').value = s.namespace; $('s-auth').value = s.auth_id; $('s-fp').value = s.fingerprint;
  $('s-secret').value = '';
  $('s-secret').placeholder = hasSecret ? '•••••••• (stored)' : 'xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx';
  $('s-secret-help').textContent = hasSecret ? 'A secret is stored. Leave empty to keep it.' : 'Shown once by PBS when the token is created.';

  $('b-id').value = b.backup_id; $('b-id').placeholder = hostname + ' (default)';
  $('b-exclude').value = (b.exclude || []).join('\n');
  $('b-defex').checked = b.default_excludes; $('b-snap').checked = b.use_snapshot;
  $('b-owner').checked = b.preserve_owner; $('b-links').checked = b.symlinks;
  $('b-conc').value = b.upload_concurrency;
  $('e-enabled').checked = !!(cfg.encryption && cfg.encryption.enabled);
  renderSources(b.sources || []);
  updateIdPreview();

  $('c-enabled').checked = c.enabled; $('c-kind').value = c.kind; $('c-time').value = c.time;
  $('c-int').value = c.interval_hours; $('c-missed').checked = c.run_missed;
  $('c-days').innerHTML = DAYS.map(([k, l]) =>
    `<label><input type="checkbox" value="${k}"${(c.days || []).indexOf(k) >= 0 ? ' checked' : ''}> ${l}</label>`).join('');
  updateScheduleFields();
}

function serverFromForm() {
  return {
    host: $('s-host').value.trim(),
    port: parseInt($('s-port').value, 10) || 8007,
    datastore: $('s-datastore').value.trim(),
    namespace: $('s-namespace').value.trim(),
    auth_id: $('s-auth').value.trim(),
    fingerprint: $('s-fp').value.trim(),
  };
}

function collectForms() {
  const c = JSON.parse(JSON.stringify(cfg));
  c.server = Object.assign(c.server, serverFromForm());
  c.backup.backup_id = $('b-id').value.trim();
  c.backup.sources = readSources();
  c.backup.exclude = $('b-exclude').value.split('\n').map((l) => l.trim()).filter(Boolean);
  c.backup.default_excludes = $('b-defex').checked;
  c.backup.use_snapshot = $('b-snap').checked;
  c.backup.preserve_owner = $('b-owner').checked;
  c.backup.symlinks = $('b-links').checked;
  c.backup.upload_concurrency = Math.min(32, Math.max(1, parseInt($('b-conc').value, 10) || 8));
  c.encryption = Object.assign({ keyfile: '' }, c.encryption || {}, { enabled: $('e-enabled').checked });
  c.schedule.enabled = $('c-enabled').checked;
  c.schedule.kind = $('c-kind').value;
  c.schedule.time = $('c-time').value || '02:00';
  c.schedule.days = Array.from($('c-days').querySelectorAll('input:checked')).map((i) => i.value);
  c.schedule.interval_hours = Math.min(168, Math.max(1, parseInt($('c-int').value, 10) || 6));
  c.schedule.run_missed = $('c-missed').checked;
  return c;
}

async function save(ev) {
  const btn = ev.target;
  const c = collectForms();
  if (c.schedule.kind === 'weekly' && c.schedule.days.length === 0) { toast('Pick at least one weekday.'); return; }
  const secret = $('s-secret').value.trim();
  btn.disabled = true;
  try {
    await api({ cmd: 'set_config', config: c, new_secret: secret || null });
    toast('Settings saved', true);
    await loadConfig();
    refreshStatus();
  } catch (e) {
    toast(e.message);
  } finally {
    btn.disabled = false;
  }
}

/* ---------- Sources ---------- */

function renderSources(list) {
  const box = $('sources');
  box.innerHTML = '';
  if (!list.length) box.innerHTML = '<div class="muted">No folders selected yet.</div>';
  list.forEach((s) => addSourceRow(s.path, s.archive));
  checkSources();
}

function addSourceRow(path, archive) {
  const box = $('sources');
  if (box.querySelector('.muted')) box.innerHTML = '';
  const row = document.createElement('div');
  row.className = 'src';
  row.innerHTML = '<input class="path" placeholder="/volume1/share/folder"><input class="arch" placeholder="archive name (auto)">' +
    '<span class="flag"></span><button title="Remove">✕</button>';
  row.querySelector('.path').value = path || '';
  row.querySelector('.arch').value = archive || '';
  row.querySelector('.path').addEventListener('change', checkSources);
  row.querySelector('button').addEventListener('click', () => { row.remove(); checkSources(); });
  box.appendChild(row);
  return row;
}

function readSources() {
  return Array.from($('sources').querySelectorAll('.src')).map((r) => ({
    path: r.querySelector('.path').value.trim(),
    archive: r.querySelector('.arch').value.trim(),
  })).filter((s) => s.path);
}

function shareOf(path) {
  const m = /^(\/volume[^/]+\/[^/]+)/.exec(path || '');
  return m ? shares.find((s) => s.path === m[1]) : null;
}

function checkSources() {
  const unreadable = [];
  $('sources').querySelectorAll('.src').forEach((r) => {
    const sh = shareOf(r.querySelector('.path').value.trim());
    const bad = sh && !sh.readable;
    r.querySelector('.flag').textContent = bad ? 'no access' : '';
    if (bad) unreadable.push(sh.name);
  });
  const w = $('share-warn');
  if (unreadable.length) {
    w.innerHTML = 'The agent cannot read: <b>' + unreadable.map(esc).join(', ') + '</b>. In DSM open Control Panel › Shared Folder › Edit › Permissions, ' +
      'choose <i>System internal user</i>, and give <b>PBSAgent</b> Read only access.';
    w.classList.remove('hidden');
  } else {
    w.classList.add('hidden');
  }
}

async function loadShares() {
  try {
    const r = await api({ cmd: 'list_shares' });
    shares = r.shares || [];
  } catch (e) {
    shares = [];
    toast('Could not list shared folders: ' + e.message);
  }
  const sel = $('share-pick');
  sel.innerHTML = '<option value="">Add a shared folder…</option>' + shares.map((s) =>
    `<option value="${esc(s.path)}">${esc(s.name)} (${esc(s.volume)}${s.btrfs ? ', btrfs' : ''}${s.readable ? '' : ', no access'})</option>`).join('');
  checkSources();
}

function updateIdPreview() { $('b-id-preview').textContent = $('b-id').value.trim() || hostname || 'nas'; }

function updateScheduleFields() {
  const k = $('c-kind').value;
  $('c-time-f').classList.toggle('hidden', k === 'interval');
  $('c-days-f').classList.toggle('hidden', k !== 'weekly');
  $('c-int-f').classList.toggle('hidden', k !== 'interval');
}

/* ---------- Encryption ---------- */

function renderEncryption(r) {
  encStatus = r.key;
  const k = r.key;
  const box = $('enc-status');
  if (!k.exists) {
    box.innerHTML = '<b>No encryption key yet.</b><div class="help">Create a new key or import an existing one below.</div>';
  } else if (k.error) {
    box.innerHTML = '<b>The key file can not be used.</b><div class="help">' + esc(k.error) + '</div>';
  } else {
    box.innerHTML = '<div class="grid"><span class="k">Key</span><span><code>' + esc(k.fingerprint || '?') + '</code></span>' +
      '<span class="k">Created</span><span>' + esc(fmtTime(k.created)) + '</span>' +
      '<span class="k">Status</span><span>' + (r.enabled ? 'Backups are encrypted' : 'Not used yet (encryption is off)') + '</span></div>';
  }
  $('btn-key-export').disabled = !k.exists || !!k.error;
  const w = $('enc-warn');
  w.innerHTML = 'If you lose this key (and every copy of it), encrypted backups can <b>never</b> be restored. Nobody can recover them, not even Synology or Proxmox.';
  w.classList.toggle('hidden', !k.exists);
}

async function loadEncryption() {
  try { renderEncryption(await api({ cmd: 'get_encryption' })); } catch (e) { toast(e.message); }
}

async function createKey() {
  const replace = !!(encStatus && encStatus.exists);
  if (replace && !confirm('A key already exists. A new key can NOT open backups made with the old key.\n\nDownload a copy of the old key first. Replace it?')) return;
  if (!replace && !confirm('Create a new encryption key?\n\nAfterwards download a copy of it and keep it safe.')) return;
  try {
    renderEncryption(await api({ cmd: 'create_key', replace: replace }));
    toast('Key created. Download a copy of it now.', true);
  } catch (e) { toast(e.message); }
}

async function exportKey() {
  const pw = $('e-export-pw').value;
  if (pw.length < 5) { toast('Enter a passphrase of at least 5 characters to protect the downloaded file.'); return; }
  try {
    const r = await api({ cmd: 'export_key', passphrase: pw });
    const blob = new Blob([r.key_json], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'pbs-encryption-key-' + String(r.key.fingerprint || 'key').replace(/:/g, '') + '.json';
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 5000);
    $('e-export-pw').value = '';
    toast('Key file downloaded', true);
  } catch (e) { toast(e.message); }
}

async function importKey() {
  const f = $('e-import-file').files[0];
  if (!f) { toast('Choose a key file first.'); return; }
  const replace = !!(encStatus && encStatus.exists);
  if (replace && !confirm('A key already exists on this NAS. Replace it with the imported key?')) return;
  try {
    const text = await f.text();
    renderEncryption(await api({ cmd: 'import_key', key_json: text, passphrase: $('e-import-pw').value || null, replace: replace }));
    $('e-import-pw').value = '';
    $('e-import-file').value = '';
    toast('Key imported', true);
  } catch (e) { toast(e.message); }
}

/* ---------- Server actions ---------- */

async function testConnection() {
  const btn = $('btn-test');
  const box = $('test-result');
  btn.disabled = true;
  box.className = 'okbox';
  box.textContent = 'Connecting…';
  try {
    const secret = $('s-secret').value.trim();
    const r = await api({ cmd: 'test_connection', server: serverFromForm(), new_secret: secret || null });
    box.className = r.ok ? 'okbox' : 'errbox';
    box.textContent = r.message;
  } catch (e) {
    box.className = 'errbox';
    box.textContent = e.message;
  } finally {
    btn.disabled = false;
  }
}

async function fetchFingerprint() {
  const host = $('s-host').value.trim();
  if (!host) { toast('Enter the host first.'); return; }
  const btn = $('btn-fp');
  btn.disabled = true;
  try {
    const r = await api({ cmd: 'fetch_fingerprint', host: host, port: parseInt($('s-port').value, 10) || 8007 });
    if (confirm(`Server certificate: ${r.subject}\n\nSHA-256 fingerprint:\n${r.fingerprint}\n\nCompare it with the fingerprint on the PBS dashboard. Use it?`)) {
      $('s-fp').value = r.fingerprint;
    }
  } catch (e) {
    toast(e.message);
  } finally {
    btn.disabled = false;
  }
}

async function runNow() {
  $('btn-run').disabled = true;
  try { await api({ cmd: 'run_now' }); toast('Backup started', true); } catch (e) { toast(e.message); }
  setTimeout(refreshStatus, 500);
}

async function cancelRun() {
  if (!confirm('Cancel the running backup? The partial snapshot is discarded.')) return;
  try { await api({ cmd: 'cancel' }); toast('Cancel requested', true); } catch (e) { toast(e.message); }
  setTimeout(refreshStatus, 500);
}

async function loadSnapshots() {
  const tb = $('snaps');
  tb.innerHTML = '<tr><td colspan="4" class="muted">Loading…</td></tr>';
  try {
    const r = await api({ cmd: 'list_snapshots' });
    tb.dataset.loaded = '1';
    const list = r.snapshots || [];
    tb.innerHTML = list.length ? list.map((s) =>
      `<tr><td>${esc(new Date(s.time * 1000).toLocaleString())}</td><td>${s.size ? esc(fmtBytes(s.size)) : '–'}</td>` +
      `<td>${s.protected ? 'yes' : ''}</td><td>${esc(s.comment || '')}</td></tr>`).join('')
      : '<tr><td colspan="4" class="muted">No snapshots for this NAS yet.</td></tr>';
  } catch (e) {
    tb.innerHTML = `<tr><td colspan="4" class="muted">${esc(e.message)}</td></tr>`;
  }
}

async function loadLog() {
  try {
    const r = await api({ cmd: 'get_logs', lines: 500 });
    const box = $('logbox');
    const atBottom = box.scrollTop + box.clientHeight >= box.scrollHeight - 20;
    box.innerHTML = (r.lines || []).map((l) => {
      const cls = / ERROR /.test(l) ? 'l-err' : / WARN /.test(l) ? 'l-warn' : '';
      return cls ? `<span class="${cls}">${esc(l)}</span>` : esc(l);
    }).join('\n');
    if (atBottom) box.scrollTop = box.scrollHeight;
  } catch (e) {
    $('logbox').textContent = e.message;
  }
}

/* ---------- Init ---------- */

document.addEventListener('DOMContentLoaded', async () => {
  document.querySelectorAll('nav a').forEach((a) => a.addEventListener('click', () => showTab(a.dataset.tab)));
  document.querySelectorAll('button.save').forEach((b) => b.addEventListener('click', save));
  $('btn-run').addEventListener('click', runNow);
  $('btn-cancel').addEventListener('click', cancelRun);
  $('btn-test').addEventListener('click', testConnection);
  $('btn-key-create').addEventListener('click', createKey);
  $('btn-key-export').addEventListener('click', exportKey);
  $('btn-key-import').addEventListener('click', importKey);
  $('btn-fp').addEventListener('click', fetchFingerprint);
  $('btn-snaps').addEventListener('click', loadSnapshots);
  $('btn-log').addEventListener('click', loadLog);
  $('btn-refresh-shares').addEventListener('click', loadShares);
  $('c-kind').addEventListener('change', updateScheduleFields);
  $('b-id').addEventListener('input', updateIdPreview);
  $('btn-add-custom').addEventListener('click', () => addSourceRow('', '').querySelector('.path').focus());
  $('share-pick').addEventListener('change', (ev) => {
    if (ev.target.value) { addSourceRow(ev.target.value, ''); checkSources(); }
    ev.target.value = '';
  });
  try {
    await loadConfig();
    await Promise.all([refreshStatus(), loadShares()]);
  } catch (e) {
    if (!(e instanceof ApiError) || $('denied').classList.contains('hidden')) {
      $('st-text').textContent = e.message;
      toast(e.message);
    }
  }
});
