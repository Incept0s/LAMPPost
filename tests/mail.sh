#!/bin/bash
#
# Mail catcher and inbox: start -> send -> read -> stop, in a throw-away prefix.
#
#   tests/mail.sh
#
# Needs python3 (its smtplib is the mail client) and the tools built (cargo
# build --release in tools/, or LAMPPOST_TOOLS=<folder with the binaries>);
# the inbox page part also needs php (cli) and curl and is skipped with a
# notice when they are missing. Nothing outside a temporary folder is
# touched, and no port below 1024 is used.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root, and the catcher refuses to. In a container
    # (CI) the test goes on as the unprivileged user "nobody".
    command -v setpriv >/dev/null || { echo "tests/mail.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
[ -x "$TOOLS/mail-catcher" ] || { echo "tests/mail.sh: $TOOLS/mail-catcher is missing - run: cd tools && cargo build --release" >&2; exit 1; }
T=$(mktemp -d)
PREFIX=$T/prefix
PASSED=0

cleanup() {
    [ -f "$PREFIX/mail/mail.pid" ] && kill "$(cat "$PREFIX/mail/mail.pid")" 2>/dev/null
    [ -n "${WEB_PID:-}" ] && kill "$WEB_PID" 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
check() {  # <description> <command...>
    local what=$1; shift
    if "$@" >/dev/null 2>&1; then ok "$what"; else fail "$what"; fi
}
refuse() {  # <description> <command...>: the command must fail
    local what=$1; shift
    if "$@" >/dev/null 2>&1; then fail "$what"; else ok "$what"; fi
}
free_port() {
    python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

mkdir -p "$PREFIX"/{mail,mailoutput,mailtodisk,htdocs/dashboard}
cp "$TOOLS/mail-catcher" "$TOOLS/lamppost-mail" "$PREFIX/mail/"
cp "$ROOT/htdocs/dashboard/"*.php "$PREFIX/htdocs/dashboard/"
sed "s|@PREFIX@|$PREFIX|g" "$ROOT/src/mailtodisk" > "$PREFIX/mailtodisk/mailtodisk"
chmod 755 "$PREFIX/mail/lamppost-mail" "$PREFIX/mailtodisk/mailtodisk"
mail() { "$PREFIX/mail/lamppost-mail" --prefix "$PREFIX" "$@"; }

echo "Mail catcher"
SMTP=$(free_port)
"$PREFIX/mail/mail-catcher" --prefix "$PREFIX" --port "$SMTP"
for _ in $(seq 1 50); do [ -f "$PREFIX/mail/mail.pid" ] && break; sleep 0.1; done
check "the catcher starts and writes its PID file" test -f "$PREFIX/mail/mail.pid"

python3 - "$SMTP" <<'PYEOF'
import smtplib, sys, time
from email.message import EmailMessage

def send(message, to, login=False):
    with smtplib.SMTP("127.0.0.1", int(sys.argv[1]), timeout=10) as smtp:
        if login:  # applications set up with an SMTP user and password
            smtp.login("app-user", "any password")
        smtp.send_message(message, to_addrs=to)
    time.sleep(1.1)  # the file name has the second of arrival: keep the order

plain = EmailMessage()
plain["From"], plain["To"], plain["Subject"] = "Shop <shop@example.test>", "ada@example.test", "Your order"
plain.set_content("Thank you for order 4711.")
send(plain, ["ada@example.test", "hidden-copy@example.test"])

rich = EmailMessage()
rich["From"], rich["To"] = "news@example.test", "ada@example.test"
rich["Subject"] = "Grüße aus Köln – Ünïcödé"
rich.set_content("Plain part")
rich.add_alternative(
    '<html><head><meta http-equiv="refresh" content="0;url=http://tracker.invalid/"></head><body>'
    '<h1>Hello</h1><script>alert(1)</script><img src="cid:logo@lamppost"><img src="http://tracker.invalid/p.gif">'
    '</body></html>', subtype="html")
rich.get_payload()[1].add_related(b"\x89PNG-not-really", "image", "png", cid="<logo@lamppost>")
rich.add_attachment(b"%PDF-1.4 test", maintype="application", subtype="pdf", filename="invoice.pdf")
rich.add_attachment(b"evil", maintype="application", subtype="octet-stream", filename="../../../etc/passwd")
send(rich, ["ada@example.test"])

latin = EmailMessage()
latin["From"], latin["To"], latin["Subject"] = "old@example.test", "ada@example.test", "Latin-1"
latin.set_content("Gruß mit Umlaut: äöü", charset="iso-8859-1")
send(latin, ["ada@example.test"], login=True)
PYEOF
printf 'From: php@example.test\nTo: ada@example.test\nSubject: From mailtodisk\n\nSent by PHP mail().\n' \
    | "$PREFIX/mailtodisk/mailtodisk"

echo "lamppost mail"
[ "$(mail status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["count"])')" = 4 ] \
    && ok "status counts 4 mails" || fail "status counts 4 mails"
check "caught mail is readable only by its owner" \
    sh -c "[ -z \"\$(find '$PREFIX/mailoutput' -type f \\( -perm -040 -o -perm -020 -o -perm -010 -o -perm -004 -o -perm -002 -o -perm -001 \\))\" ]"
LIST=$(mail list --json)
id_of() {  # <subject>: the id of the mail with that subject
    printf '%s' "$LIST" | python3 -c 'import json,sys; print(next(m["id"] for m in json.load(sys.stdin) if m["subject"] == sys.argv[1]))' "$1"
}
ORDER=$(id_of "Your order"); RICH=$(id_of "Grüße aus Köln – Ünïcödé"); LATIN=$(id_of "Latin-1"); DISK=$(id_of "From mailtodisk")
ok "list decodes subjects, including non-ASCII ones"
check "list is for people too" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' list | grep -q 'Your order'"
check "show prints the text" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show '$ORDER' | grep -q 'order 4711'"
check "show knows the envelope recipients (Bcc)" \
    sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show '$ORDER' --json | grep -q 'hidden-copy@example.test'"
check "another charset is decoded" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show '$LATIN' --text | grep -q 'äöü'"
check "a mail from mailtodisk is read" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show '$DISK' --text | grep -q 'PHP mail()'"
check "latest is the newest mail" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show latest --text | grep -q 'PHP mail()'"
check "--raw is the file as received" sh -c "'$PREFIX/mail/lamppost-mail' --prefix '$PREFIX' show '$RICH' --raw | grep -q '^X-LAMPPost-Rcpt-To: ada@example.test'"
HTML=$(mail show "$RICH" --html)
case "$HTML" in *'src="data:image/png;base64,'*) ok "inline images are embedded" ;; *) fail "inline images are embedded" ;; esac
case "$HTML" in *http-equiv*) fail "meta refresh is removed" ;; *) ok "meta refresh is removed" ;; esac
NAMES=$(mail show "$RICH" --json | python3 -c 'import json,sys; print(" ".join(a["name"] for a in json.load(sys.stdin)["attachments"]))')
[ "$NAMES" = "attachment-1.png invoice.pdf passwd" ] && ok "attachment names never contain a path ($NAMES)" || fail "attachment names: $NAMES"
[ "$(mail attachment "$RICH" 2)" = "%PDF-1.4 test" ] && ok "an attachment's content" || fail "an attachment's content"
mail attachment "$RICH" 2 --out "$T/saved.pdf" >/dev/null && check "attachment --out writes the file" grep -q PDF "$T/saved.pdf"
refuse "an attachment number that does not exist" mail attachment "$RICH" 9
refuse "an id with a path is refused" mail show "../mail/mail.pid"
refuse "an id that is not a mail is refused" mail show "mail.log"
ln -s /etc/hostname "$PREFIX/mailoutput/mail-20260101-000000-1.eml"
refuse "a symlink in the folder is not a mail" mail show "mail-20260101-000000-1.eml"
rm "$PREFIX/mailoutput/mail-20260101-000000-1.eml"
[ "$(LAMPPOST_POWER=ac mail status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["interval"])')" = 5 ] \
    && ok "plugged in: the inbox looks every 5 s" || fail "interval on mains"
[ "$(LAMPPOST_POWER=battery mail status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["interval"])')" = 20 ] \
    && ok "on battery: every 20 s" || fail "interval on battery"
printf '[Common]\nsavepower = never\n' > "$PREFIX/lamppost-control.ini"
[ "$(LAMPPOST_POWER=battery mail status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["interval"])')" = 5 ] \
    && ok "Config > Power 'Never': every 5 s even on battery" || fail "interval with savepower = never"
printf '[Common]\nsavepower = always\n' > "$PREFIX/lamppost-control.ini"
[ "$(LAMPPOST_POWER=ac mail status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["interval"])')" = 20 ] \
    && ok "Config > Power 'Always': every 20 s" || fail "interval with savepower = always"

if command -v php >/dev/null 2>&1 && command -v curl >/dev/null 2>&1; then
    echo "Inbox page"
    WEB=$(free_port)
    php -S "127.0.0.1:$WEB" -t "$PREFIX/htdocs" >"$T/php.log" 2>&1 &
    WEB_PID=$!
    URL="http://127.0.0.1:$WEB/dashboard/mail.php"
    for _ in $(seq 1 50); do curl -s -o /dev/null "$URL" && break; sleep 0.1; done
    PAGE=$(curl -s -D "$T/page.headers" "$URL")
    TOKEN=$(printf '%s' "$PAGE" | sed -n 's/.*data-token="\([0-9a-f]\{64\}\)".*/\1/p')
    [ -n "$TOKEN" ] && ok "the page loads" || fail "the page loads"
    check "the page allows only its own scripts" grep -qi "^content-security-policy:.*script-src 'nonce-" "$T/page.headers"
    check "the token file is private" sh -c "{ stat -c %a '$PREFIX/mail/web-token' 2>/dev/null || stat -f %Lp '$PREFIX/mail/web-token'; } | grep -qx 600"
    check "list as JSON" sh -c "curl -sf '$URL?action=list' | grep -q 'Your order'"
    check "one mail as JSON" sh -c "curl -sf '$URL?action=show&id=$RICH' | grep -q 'invoice.pdf'"
    curl -s -D "$T/html.headers" -o "$T/html.body" "$URL?action=html&id=$RICH"
    check "mail HTML is sandboxed" grep -qi "^content-security-policy: sandbox allow-popups" "$T/html.headers"
    check "mail HTML may not load anything by default" grep -qi "default-src 'none'.*img-src data:;" "$T/html.headers"
    curl -s -D "$T/images.headers" -o /dev/null "$URL?action=html&id=$RICH&images=1"
    check "'Load images' allows images only" grep -qi "img-src data: http: https:;" "$T/images.headers"
    curl -s -D "$T/file.headers" -o "$T/file.body" "$URL?action=attachment&id=$RICH&n=3"
    check "attachments are downloads" grep -qi '^content-disposition: attachment; filename="passwd"' "$T/file.headers"
    check "attachments are never shown as a page" grep -qi "^content-type: application/octet-stream" "$T/file.headers"
    [ "$(cat "$T/file.body")" = evil ] && ok "the attachment's content" || fail "the attachment's content"
    [ "$(curl -s -o /dev/null -w '%{http_code}' "$URL?action=show&id=../mail/mail.pid")" = 400 ] \
        && ok "a bad id is refused" || fail "a bad id is refused"
    [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Host: evil.example' "$URL?action=list")" = 403 ] \
        && ok "another host name is refused (DNS rebinding)" || fail "another host name is refused"
    [ "$(curl -s -o /dev/null -w '%{http_code}' -d "action=delete&id=$ORDER" "$URL")" = 403 ] \
        && ok "delete without the token is refused" || fail "delete without the token is refused"
    [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Origin: http://evil.example' -d "action=delete&id=$ORDER&token=$TOKEN" "$URL")" = 403 ] \
        && ok "delete from another site is refused" || fail "delete from another site is refused"
    [ "$(curl -s -o /dev/null -w '%{http_code}' "$URL?action=delete&id=$ORDER&token=$TOKEN")" = 400 ] \
        && ok "delete with GET is refused" || fail "delete with GET is refused"
    check "all 4 mails are still there" sh -c "[ \"\$(ls '$PREFIX/mailoutput' | wc -l)\" -eq 4 ]"
    [ "$(curl -s -o /dev/null -w '%{http_code}' -d "action=delete&id=$ORDER&token=$TOKEN" "$URL")" = 200 ] \
        && ok "delete with the token" || fail "delete with the token"
    check "the mail is gone" sh -c "[ ! -e '$PREFIX/mailoutput/$ORDER' ]"
    kill "$WEB_PID" 2>/dev/null; WEB_PID=
else
    echo "Inbox page: SKIPPED (php and curl are needed)"
    mail delete "$ORDER" >/dev/null
fi

echo "Deleting and stopping"
mail delete "$LATIN" >/dev/null && check "delete removes one mail" sh -c "[ ! -e '$PREFIX/mailoutput/$LATIN' ]"
touch "$PREFIX/mailoutput/notes.txt"
mail clear >/dev/null
check "clear removes the mails and nothing else" sh -c "[ \"\$(ls '$PREFIX/mailoutput')\" = notes.txt ]"
kill "$(cat "$PREFIX/mail/mail.pid")"
for _ in $(seq 1 50); do [ -f "$PREFIX/mail/mail.pid" ] || break; sleep 0.1; done
check "the catcher stops and removes its PID file" test ! -e "$PREFIX/mail/mail.pid"

echo "mail: all $PASSED checks passed"
