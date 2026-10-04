<?php
// LAMPPost dashboard - the inbox of the mail catcher.
//
// All reading of mail is done by <prefix>/mail/lamppost-mail (the same tool
// as "lamppost mail" in a terminal); this page only shows what it returns.
//
// Mail is untrusted. Nothing from a mail is written into this page as HTML:
// the script below builds the page with textContent only, and a mail's HTML
// part is shown in a sandboxed frame (no scripts, no access to this page)
// under a Content-Security-Policy that loads nothing from the network unless
// "Load images" is pressed.

$prefix = dirname(__DIR__, 2);
$tool = "$prefix/mail/lamppost-mail";
const MAIL_ID = '/^mail-[0-9]{8}-[0-9]{6}-[0-9]+(-[0-9]+)?\.eml$/';

function deny(int $code, string $text): void {
    http_response_code($code);
    header('Content-Type: text/plain; charset=utf-8');
    header('X-Content-Type-Options: nosniff');
    echo $text, "\n";
    exit;
}

// Only for this computer's own names: a foreign domain that points at
// 127.0.0.1 (DNS rebinding) must not be able to read the mail.
$host = strtolower(preg_replace('/:\d+$/', '', $_SERVER['HTTP_HOST'] ?? ''));
if (!($host === 'localhost' || str_ends_with($host, '.localhost') || $host === '127.0.0.1' || $host === '[::1]')) {
    deny(403, 'The LAMPPost inbox is only available on localhost.');
}

/** Runs lamppost-mail with these arguments (no shell): [exit code, output, errors]. */
function mail_tool(array $args): array {
    global $prefix, $tool;
    if (!function_exists('proc_open')) {
        return [127, '', 'proc_open is disabled in php.ini (disable_functions); the inbox needs it.'];
    }
    $proc = @proc_open(
        array_merge([$tool, '--prefix', $prefix], $args),
        [0 => ['file', '/dev/null', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
        $pipes
    );
    if (!is_resource($proc)) {
        return [127, '', "Could not run $tool."];
    }
    $out = stream_get_contents($pipes[1]);
    $err = stream_get_contents($pipes[2]);
    fclose($pipes[1]);
    fclose($pipes[2]);
    return [proc_close($proc), (string)$out, trim((string)$err)];
}

function mail_id(): string {
    $id = (string)($_REQUEST['id'] ?? '');
    if (!preg_match(MAIL_ID, $id)) {
        deny(400, 'Not a mail id.');
    }
    return $id;
}

/** The output of the tool, or the tool's error as an HTTP error. */
function tool_output(array $args): string {
    [$code, $out, $err] = mail_tool($args);
    if ($code !== 0) {
        deny($code === 127 ? 500 : 404, $err !== '' ? $err : 'lamppost-mail failed.');
    }
    return $out;
}

function send_json(string $json): void {
    header('Content-Type: application/json; charset=utf-8');
    header('X-Content-Type-Options: nosniff');
    header('Cache-Control: no-store');
    echo $json;
    exit;
}

/** The secret that delete requests must carry, so no other web page can
 *  delete mail by sending a form to localhost. */
function web_token(): string {
    global $prefix;
    $file = "$prefix/mail/web-token";
    $token = @file_get_contents($file);
    if (!is_string($token) || !preg_match('/^[0-9a-f]{64}$/', $token)) {
        $token = bin2hex(random_bytes(32));
        $old = umask(0077);
        @file_put_contents($file, $token, LOCK_EX);
        umask($old);
    }
    return $token;
}

function port_open(int $port): bool {
    $fp = @fsockopen('127.0.0.1', $port, $errno, $errstr, 0.3);
    if ($fp) { fclose($fp); return true; }
    return false;
}

$action = (string)($_REQUEST['action'] ?? '');

// ------------------------------------------------------------ changing things
if ($_SERVER['REQUEST_METHOD'] === 'POST') {
    $site = $_SERVER['HTTP_SEC_FETCH_SITE'] ?? '';
    $origin = $_SERVER['HTTP_ORIGIN'] ?? '';
    $origin_host = $origin === '' ? '' : (string)parse_url($origin, PHP_URL_HOST)
        . (parse_url($origin, PHP_URL_PORT) ? ':' . parse_url($origin, PHP_URL_PORT) : '');
    if (($site !== '' && $site !== 'same-origin')
        || ($origin !== '' && strtolower($origin_host) !== strtolower($_SERVER['HTTP_HOST'] ?? ''))
        || !hash_equals(web_token(), (string)($_POST['token'] ?? ''))) {
        deny(403, 'This request did not come from the LAMPPost inbox page.');
    }
    if ($action === 'delete') {
        tool_output(['delete', mail_id()]);
    } elseif ($action === 'clear') {
        tool_output(['clear']);
    } else {
        deny(400, 'Unknown action.');
    }
    send_json('{"ok":true}');
}

// --------------------------------------------------------------- reading mail
if ($action === 'list') {
    send_json(tool_output(['list', '--json']));
}
if ($action === 'status') {
    $state = json_decode(tool_output(['status', '--json']), true) ?: [];
    $state['catcher'] = port_open(25);
    send_json(json_encode($state));
}
if ($action === 'show') {
    send_json(tool_output(['show', mail_id(), '--json']));
}
if ($action === 'raw') {
    $raw = tool_output(['show', mail_id(), '--raw']);
    header('Content-Type: text/plain; charset=utf-8');
    header('X-Content-Type-Options: nosniff');
    header("Content-Security-Policy: sandbox; default-src 'none'");
    header('Cache-Control: no-store');
    echo $raw;
    exit;
}
if ($action === 'html') {
    $document = tool_output(['show', mail_id(), '--html']);
    // links open in a new tab instead of inside the frame
    $document = preg_replace('/<head\b[^>]*>/i', '$0<base target="_blank">', $document, 1, $placed);
    if (!$placed) {
        $document = '<base target="_blank">' . $document;
    }
    $images = !empty($_GET['images']) ? 'data: http: https:' : 'data:';
    header('Content-Type: text/html; charset=utf-8');
    header('X-Content-Type-Options: nosniff');
    header('Referrer-Policy: no-referrer');
    header('Cache-Control: no-store');
    // no scripts, no forms, no plugins, nothing from the network except
    // (on request) images; "sandbox" also holds when the address is opened
    // directly instead of inside the inbox's frame
    header("Content-Security-Policy: sandbox allow-popups allow-popups-to-escape-sandbox; default-src 'none'; "
        . "style-src 'unsafe-inline'; img-src $images; font-src data:; form-action 'none'; frame-ancestors 'self'");
    echo $document;
    exit;
}
if ($action === 'attachment') {
    $id = mail_id();
    $n = (int)($_GET['n'] ?? 0);
    $details = json_decode(tool_output(['show', $id, '--json']), true) ?: [];
    $name = '';
    foreach ($details['attachments'] ?? [] as $item) {
        if (($item['n'] ?? 0) === $n) {
            $name = (string)$item['name'];
        }
    }
    if ($name === '') {
        deny(404, 'No such attachment.');
    }
    $data = tool_output(['attachment', $id, (string)$n]);
    // always a download, never shown by the browser, whatever the mail claims it is
    $ascii = preg_replace('/[^A-Za-z0-9._-]/', '_', $name);
    header('Content-Type: application/octet-stream');
    header('X-Content-Type-Options: nosniff');
    header("Content-Security-Policy: sandbox; default-src 'none'");
    header('Cache-Control: no-store');
    header("Content-Disposition: attachment; filename=\"$ascii\"; filename*=UTF-8''" . rawurlencode($name));
    header('Content-Length: ' . strlen($data));
    echo $data;
    exit;
}
if ($action !== '') {
    deny(400, 'Unknown action.');
}

// ------------------------------------------------------------------- the page
$nonce = base64_encode(random_bytes(18));
$token = web_token();
header('Content-Type: text/html; charset=utf-8');
header('X-Content-Type-Options: nosniff');
header('Referrer-Policy: no-referrer');
header("Content-Security-Policy: default-src 'none'; script-src 'nonce-$nonce'; style-src 'nonce-$nonce'; "
    . "img-src 'self'; connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
?><!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Mail - LAMPPost</title>
<style nonce="<?= $nonce ?>">
  :root { --orange: #fb7a24; --dark: #2f2f2f; --line: #e6e6e6; }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: system-ui, "Cantarell", "Segoe UI", sans-serif; color: var(--dark); background: #f4f4f4; }
  header { background: var(--dark); color: #fff; }
  .bar { max-width: 1200px; margin: 0 auto; padding: 14px 20px; display: flex; align-items: center; gap: 14px; flex-wrap: wrap; }
  .bar img { width: 40px; height: 40px; }
  .bar b { font-size: 1.4rem; letter-spacing: .02em; }
  nav { margin-left: auto; display: flex; gap: 18px; flex-wrap: wrap; }
  nav a { color: #fff; text-decoration: none; opacity: .85; }
  nav a:hover, nav a.here { opacity: 1; color: var(--orange); }
  main { max-width: 1200px; margin: 0 auto; padding: 22px 20px 40px; }
  .top { display: flex; align-items: baseline; gap: 12px; flex-wrap: wrap; margin-bottom: 14px; }
  .top h1 { margin: 0; font-size: 1.5rem; font-weight: 600; }
  .top .count { color: #777; }
  .top .grow { flex: 1; }
  button { font: inherit; padding: 6px 14px; border: 1px solid #ccc; border-radius: 5px; background: #fff; color: var(--dark); cursor: pointer; }
  button:hover { border-color: var(--orange); }
  button:disabled { opacity: .5; cursor: default; border-color: #ccc; }
  button.danger:hover { border-color: #c8432f; color: #c8432f; }
  .note { background: #fff7ef; border: 1px solid #f7d3b5; border-radius: 6px; padding: 10px 14px; margin-bottom: 14px; }
  .note.error { background: #fdf0ee; border-color: #efc1ba; }
  .hidden { display: none !important; }
  .columns { display: grid; grid-template-columns: minmax(280px, 380px) 1fr; gap: 18px; align-items: start; }
  @media (max-width: 860px) { .columns { grid-template-columns: 1fr; } }
  .card { background: #fff; border-radius: 6px; box-shadow: 0 1px 3px rgba(0,0,0,.08); }
  .list { overflow: hidden; }
  .row { display: block; width: 100%; text-align: left; border: 0; border-radius: 0; border-bottom: 1px solid var(--line); padding: 10px 14px; background: #fff; }
  .row:last-child { border-bottom: 0; }
  .row:hover { background: #fafafa; border-color: var(--line); }
  .row.selected { background: #fff3e9; box-shadow: inset 3px 0 0 var(--orange); }
  .row .line { display: flex; gap: 8px; align-items: baseline; }
  .row .from { font-weight: 600; flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row .date { color: #777; font-size: .82rem; white-space: nowrap; }
  .row .subject { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; margin-top: 2px; }
  .row .clip { color: #777; font-size: .82rem; }
  .empty { padding: 26px 18px; color: #777; }
  .detail { padding: 18px 20px 20px; min-width: 0; }
  .detail h2 { margin: 0 0 10px; font-size: 1.2rem; overflow-wrap: anywhere; }
  .fields { display: grid; grid-template-columns: max-content 1fr; gap: 3px 12px; margin: 0 0 12px; font-size: .93rem; }
  .fields dt { color: #777; }
  .fields dd { margin: 0; overflow-wrap: anywhere; }
  .files { display: flex; gap: 8px; flex-wrap: wrap; margin-bottom: 12px; }
  .files a { border: 1px solid #ccc; border-radius: 5px; padding: 4px 10px; color: var(--dark); text-decoration: none; font-size: .9rem; }
  .files a:hover { border-color: var(--orange); }
  .files small { color: #777; }
  .tabs { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; border-bottom: 1px solid var(--line); padding-bottom: 10px; margin-bottom: 12px; }
  .tabs button.on { border-color: var(--orange); color: var(--orange); font-weight: 600; }
  .tabs .grow { flex: 1; }
  .images { font-size: .9rem; color: #777; margin-bottom: 10px; display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  iframe { width: 100%; height: 62vh; min-height: 380px; border: 1px solid var(--line); border-radius: 5px; background: #fff; }
  pre { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font: .9rem/1.45 ui-monospace, "DejaVu Sans Mono", monospace; max-height: 62vh; overflow: auto; }
  pre.text { font-family: inherit; font-size: .97rem; }
</style>
</head>
<body data-token="<?= htmlspecialchars($token, ENT_QUOTES) ?>">
<header>
  <div class="bar">
    <img src="lamppost.svg" alt="">
    <b>LAMPPost</b> <span>Mail Catcher</span>
    <nav>
      <a href="/dashboard/">Dashboard</a>
      <a href="/dashboard/mail.php" class="here">Mail</a>
      <a href="/phpmyadmin/">phpMyAdmin</a>
    </nav>
  </div>
</header>
<main>
  <div class="top">
    <h1>Mail</h1>
    <span class="count" id="count"></span>
    <span class="grow"></span>
    <button id="refresh">Refresh</button>
    <button id="clear" class="danger" disabled>Delete all</button>
  </div>
  <div class="note hidden" id="catcher">The Mail Catcher module is stopped: mail from PHP's <code>mail()</code> is still saved, but nothing listens on SMTP port 25. Start it in the control panel.</div>
  <div class="note error hidden" id="error"></div>
  <div class="columns">
    <div class="card list" id="list"><div class="empty">Loading ...</div></div>
    <div class="card detail" id="detail"><div class="empty">Select a mail.</div></div>
  </div>
</main>
<script nonce="<?= $nonce ?>">
"use strict";
// Everything from a mail goes into the page as text (textContent), never as
// HTML. The HTML part of a mail is only ever shown by the sandboxed frame.
const token = document.body.dataset.token;
const $ = (id) => document.getElementById(id);
const state = { mails: [], selected: "", tab: "", images: false, count: -1, newest: "", interval: 5, timer: 0 };

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value);
  }
  node.append(...children);
  return node;
}

function showError(text) {
  $("error").textContent = text;
  $("error").classList.toggle("hidden", !text);
}

async function get(action, params = {}, type = "json") {
  const url = "mail.php?" + new URLSearchParams({ action, ...params });
  const response = await fetch(url, { cache: "no-store" });
  if (!response.ok) throw new Error((await response.text()).trim() || response.statusText);
  return type === "json" ? response.json() : response.text();
}

async function post(action, params = {}) {
  const body = new URLSearchParams({ action, token, ...params });
  const response = await fetch("mail.php", { method: "POST", body });
  if (!response.ok) throw new Error((await response.text()).trim() || response.statusText);
}

function size(bytes) {
  return bytes < 1000 ? bytes + " B" : bytes < 1e6 ? (bytes / 1e3).toFixed(1) + " kB" : (bytes / 1e6).toFixed(1) + " MB";
}

// ---------------------------------------------------------------------- list
function drawList() {
  const list = $("list");
  list.replaceChildren();
  const n = state.mails.length;
  $("count").textContent = n === 0 ? "" : n === 1 ? "1 mail" : n + " mails";
  $("clear").disabled = n === 0;
  if (n === 0) {
    list.append(el("div", { class: "empty", text:
      "No mail yet. Mail sent with PHP's mail() or to the SMTP server on localhost port 25 is caught and shown here - it is never delivered." }));
    return;
  }
  for (const mail of state.mails) {
    list.append(el("button", { class: "row" + (mail.id === state.selected ? " selected" : ""), onclick: () => select(mail.id) },
      el("div", { class: "line" },
        el("span", { class: "from", text: mail.from || "(no sender)" }),
        el("span", { class: "date", text: mail.date_text })),
      el("div", { class: "line" },
        el("span", { class: "subject", text: mail.subject || "(no subject)" }),
        mail.attachments ? el("span", { class: "clip", text: "+ files" }) : "")));
  }
}

async function loadList() {
  try {
    state.mails = await get("list");
    showError("");
  } catch (error) {
    showError("Could not read the mail: " + error.message);
    return;
  }
  if (state.selected && !state.mails.some((mail) => mail.id === state.selected)) {
    state.selected = "";
    $("detail").replaceChildren(el("div", { class: "empty", text: "Select a mail." }));
  }
  drawList();
  const wanted = location.hash.slice(1);
  if (!state.selected && state.mails.some((mail) => mail.id === wanted)) select(wanted);
}

// -------------------------------------------------------------------- detail
async function select(id) {
  state.selected = id;
  state.images = false;
  // the address names the open mail, so a reload shows it again
  history.replaceState(null, "", "#" + id);
  drawList();
  let mail;
  try {
    mail = await get("show", { id });
  } catch (error) {
    showError("Could not open the mail: " + error.message);
    return;
  }
  if (state.selected !== id) return;
  showError("");
  state.tab = mail.has_html ? "html" : "text";
  drawDetail(mail);
}

function drawDetail(mail) {
  const fields = el("dl", { class: "fields" });
  const rows = [["From", mail.from], ["To", mail.to], ["Cc", mail.cc], ["Reply-To", mail.reply_to],
    ["Sent to", mail.envelope_to && mail.envelope_to !== mail.to ? mail.envelope_to : ""], ["Date", mail.date_text]];
  for (const [label, value] of rows) {
    if (value) fields.append(el("dt", { text: label }), el("dd", { text: value }));
  }
  const files = el("div", { class: "files" });
  for (const file of mail.attachments) {
    files.append(el("a", { href: "mail.php?" + new URLSearchParams({ action: "attachment", id: mail.id, n: file.n }) },
      file.name + " ", el("small", { text: size(file.size) })));
  }
  const body = el("div");
  const tab = (key, label) => el("button", { class: state.tab === key ? "on" : "", onclick: () => { state.tab = key; drawDetail(mail); } }, label);
  const tabs = el("div", { class: "tabs" },
    mail.has_html ? tab("html", "HTML") : "", tab("text", "Text"), tab("raw", "Source"),
    el("span", { class: "grow" }),
    el("button", { class: "danger", onclick: () => remove(mail.id) }, "Delete"));
  $("detail").replaceChildren(el("h2", { text: mail.subject || "(no subject)" }), fields,
    mail.attachments.length ? files : "", tabs, body);

  if (state.tab === "html") {
    const params = { action: "html", id: mail.id };
    if (state.images) params.images = "1";
    else {
      body.append(el("div", { class: "images" }, "Images from the internet are not loaded.",
        el("button", { onclick: () => { state.images = true; drawDetail(mail); } }, "Load images")));
    }
    // no scripts, no access to this page; links open in a new tab
    body.append(el("iframe", { sandbox: "allow-popups allow-popups-to-escape-sandbox", referrerpolicy: "no-referrer",
      title: "The mail's HTML part", src: "mail.php?" + new URLSearchParams(params) }));
  } else if (state.tab === "text") {
    body.append(el("pre", { class: "text", text: mail.text || "(this mail has no text)" }));
  } else {
    const pre = el("pre", { text: "Loading ..." });
    body.append(pre);
    get("raw", { id: mail.id }, "text").then((text) => { pre.textContent = text; },
      (error) => { pre.textContent = "Could not load the source: " + error.message; });
  }
}

async function remove(id) {
  try {
    await post("delete", { id });
  } catch (error) {
    showError("Could not delete the mail: " + error.message);
    return;
  }
  state.selected = "";
  history.replaceState(null, "", location.pathname);
  $("detail").replaceChildren(el("div", { class: "empty", text: "Select a mail." }));
  await loadList();
  state.count = state.mails.length;
}

$("clear").addEventListener("click", async () => {
  const n = state.mails.length;
  if (!confirm("Delete " + (n === 1 ? "this mail" : "all " + n + " mails") + "? This cannot be undone.")) return;
  try {
    await post("clear");
  } catch (error) {
    showError("Could not delete the mails: " + error.message);
  }
  await loadList();
});
$("refresh").addEventListener("click", () => check(true));

// --------------------------------------------------------------- live update
// Asks for new mail only while this tab is visible, and less often when the
// control panel is saving power (Config > Power): the server tells how often.
async function check(force = false) {
  clearTimeout(state.timer);
  try {
    const status = await get("status");
    state.interval = Math.max(2, status.interval || 5);
    $("catcher").classList.toggle("hidden", status.catcher !== false);
    if (force || status.count !== state.count || status.newest !== state.newest) {
      state.count = status.count;
      state.newest = status.newest;
      await loadList();
    }
  } catch (error) {
    showError("Could not reach LAMPPost: " + error.message);
  }
  if (!document.hidden) state.timer = setTimeout(check, state.interval * 1000);
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) clearTimeout(state.timer);
  else check();
});
check(true);
</script>
</body>
</html>
