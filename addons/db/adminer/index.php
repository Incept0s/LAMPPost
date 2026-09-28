<?php
/*
 * LAMPPost: Adminer for the lamppost-db database instances.
 *
 * Copied to htdocs/adminer/ by "lamppost db admin" and replaced when
 * lamppost-db brings a newer one, so edits here do not last. Adminer itself
 * is not part of LAMPPost: this page loads the distribution's Adminer, or an
 * adminer.php saved next to this file.
 *
 * The instances have no passwords (a development machine, like LAMPPost's
 * MariaDB), and Adminer refuses empty passwords. So this page lets Adminer
 * log in without one - for requests from this computer only.
 *
 * lamppost-db adminer shim, revision 2
 */

if (!in_array($_SERVER['REMOTE_ADDR'] ?? '', ['127.0.0.1', '::1'], true)) {
    http_response_code(403);
    exit("Adminer is only available from this computer.\n");
}

$lamppost_adminer = null;
foreach ([__DIR__ . '/adminer.php', '/usr/share/adminer/adminer.php'] as $candidate) {
    if (is_file($candidate)) {
        $lamppost_adminer = $candidate;
        break;
    }
}
if ($lamppost_adminer === null) {
    http_response_code(404);
    header('Content-Type: text/plain; charset=utf-8');
    exit("Adminer is not installed.\n\n"
        . "Debian/Ubuntu: sudo apt install adminer\n"
        . "Other systems: download adminer.php from https://www.adminer.org/\n"
        . "and save it as " . __DIR__ . "/adminer.php\n");
}

// ?lamppost=<instance>: log in to that instance straight away. Everything
// comes from its instance.ini, so the address carries no credentials.
// Adminer answers the login with a redirect that keeps "lamppost" and adds
// "username"; from then on it is logged in and this must not run again.
$lamppost_name = $_GET['lamppost'] ?? '';
if (is_string($lamppost_name) && !isset($_GET['username']) && preg_match('/^[a-z][a-z0-9-]{1,30}$/', $lamppost_name)) {
    $dir = dirname(__DIR__, 2) . "/databases/$lamppost_name";
    $ini = @parse_ini_file("$dir/instance.ini", false, INI_SCANNER_RAW);
    $port = is_array($ini) ? (string) ($ini['port'] ?? '') : '';
    $server = "127.0.0.1:$port";
    $login = [
        'postgresql' => ['pgsql', $server, 'postgres', 'postgres'],
        'sqlite' => ['sqlite', '', '', "$dir/data/$lamppost_name.sqlite"],
        'mariadb' => ['server', $server, 'root', ''],
        'mysql' => ['server', $server, 'root', ''],
    ][is_array($ini) ? ($ini['engine'] ?? '') : ''] ?? null;
    if ($login !== null) {
        [$driver, $server, $username, $db] = $login;
        $_POST['auth'] = ['driver' => $driver, 'server' => $server, 'username' => $username,
                          'password' => '', 'db' => $db];
        $lamppost_login = true;
    }
}

/** Adminer's hook for customising it: allow the empty password. */
function adminer_object() {
    // Adminer 5 lives in the namespace "Adminer", Adminer 4 does not
    if (!class_exists('LamppostAdminerBase', false)) {
        class_alias(class_exists('Adminer\Adminer', false) ? 'Adminer\Adminer' : 'Adminer', 'LamppostAdminerBase');
    }
    if (!class_exists('LamppostAdminer', false)) {
        class LamppostAdminer extends LamppostAdminerBase {
            function login($login, $password) {
                return true;
            }

            // Adminer 6 wants a form token with every login. The login above
            // is this page's own and has none; any other keeps the check.
            function verifyLoginToken() {
                return empty($GLOBALS['lamppost_login']) && parent::verifyLoginToken();
            }
        }
    }
    return new LamppostAdminer();
}

include $lamppost_adminer;
