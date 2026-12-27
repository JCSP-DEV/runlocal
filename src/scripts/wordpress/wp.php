<?php
// Usage: wp.php info | check | database | login <user id> | debug <on|off> | update [core | plugin:<file> | theme:<name>]...
// Runs as the app's user in its WordPress folder. A plugin can print anything, so the answer goes after a mark.
$op = $argv[1];
$args = array_slice($argv, 2);
$answer = function ($value) { echo "\n@runlocal@", json_encode($value, JSON_INVALID_UTF8_SUBSTITUTE), "\n"; };

if ($op === 'debug') {
    $path = realpath('wp-config.php');
    $code = preg_replace('/^[ \t]*define\(\s*[\'"]WP_DEBUG(_LOG|_DISPLAY)?[\'"]\s*,[^\n]*\);[^\n]*\n/m', '', file_get_contents($path));
    if ($args[0] === 'on') {
        // The app's PHP configuration already sends errors to its private log.
        $code = preg_replace('/^<\?php\b[^\n]*\n/', '$0' . "define('WP_DEBUG', true);\ndefine('WP_DEBUG_DISPLAY', false);\n", $code, 1, $count);
        if (!$count) { fwrite(STDERR, "wp-config.php does not start with <?php on its own line.\n"); exit(1); }
    }
    try { token_get_all($code, TOKEN_PARSE); } catch (ParseError $e) { fwrite(STDERR, "wp-config.php is written in an unusual way: change WP_DEBUG by hand.\n"); exit(1); }
    file_put_contents("$path.new", $code);
    chmod("$path.new", fileperms($path) & 0777);
    rename("$path.new", $path);
    exit(0);
}

$url = parse_url(getenv('RUNLOCAL_URL'));
$_SERVER['HTTP_HOST'] = $_SERVER['SERVER_NAME'] = $url['host'];
$_SERVER['REQUEST_URI'] = '/';
$_SERVER['REQUEST_METHOD'] = 'GET';
$_SERVER['REMOTE_ADDR'] = '127.0.0.1';
if ($url['scheme'] === 'https') $_SERVER['HTTPS'] = 'on';
if (!defined('FS_METHOD')) define('FS_METHOD', 'direct');
require getcwd() . '/wp-load.php';
foreach (['file', 'misc', 'plugin', 'theme', 'update', 'upgrade', 'class-wp-upgrader'] as $file) require_once ABSPATH . "wp-admin/includes/$file.php";

if ($op === 'check') { $answer(true); exit(0); }
if ($op === 'database') { wp_upgrade(); $answer(true); exit(0); }

if ($op === 'login') {
    foreach (glob(ABSPATH . 'runlocal-login-*.php') as $old) unlink($old);
    $user = get_user_by('id', (int) $args[0]);
    if (!$user || !user_can($user, 'manage_options')) { fwrite(STDERR, "That user is not an administrator of this WordPress.\n"); exit(1); }
    $name = 'runlocal-login-' . bin2hex(random_bytes(24)) . '.php';
    $until = time() + 60;
    // It deletes itself, so it works once.
    file_put_contents(ABSPATH . $name, "<?php\nif (!@unlink(__FILE__) || time() > $until) { http_response_code(403); exit('This link has expired. Ask for another one in the panel.'); }\n"
        . "require __DIR__ . '/wp-load.php';\nnocache_headers();\nwp_set_auth_cookie($user->ID);\nwp_safe_redirect(admin_url());\n");
    $answer($name);
    exit(0);
}

wp_version_check();
wp_update_plugins();
wp_update_themes();
$core = get_preferred_from_update_core();
$core = $core && $core->response === 'upgrade' ? $core : null;
$plugins = get_plugin_updates();
$themes = get_theme_updates();

if ($op === 'info') {
    $list = [];
    foreach (get_plugins() as $file => $p) $list[] = ['id' => "plugin:$file", 'type' => 'Plugin', 'name' => $p['Name'], 'version' => $p['Version'], 'active' => is_plugin_active($file), 'new' => $plugins[$file]->update->new_version ?? null];
    foreach (wp_get_themes() as $slug => $t) $list[] = ['id' => "theme:$slug", 'type' => 'Theme', 'name' => $t->get('Name'), 'version' => $t->get('Version'), 'active' => in_array($slug, [get_stylesheet(), get_template()], true), 'new' => $themes[$slug]->update['new_version'] ?? null];
    $admins = array_map(fn($u) => [$u->ID, $u->user_login], get_users(['role' => 'administrator', 'number' => 50]));
    $answer(['version' => wp_get_wp_version_safe(), 'new' => $core->version ?? null, 'debug' => (bool) WP_DEBUG, 'admins' => $admins, 'items' => $list]);
    exit(0);
}

function wp_get_wp_version_safe() { require ABSPATH . WPINC . '/version.php'; return $wp_version; }

$all = !$args;
$failed = 0;
$report = function ($name, $result, $skin) use (&$failed) {
    $ok = $result && !is_wp_error($result) && !$skin->get_errors()->has_errors();
    if (!$ok) $failed++;
    $why = is_wp_error($result) ? $result->get_error_message() : $skin->get_error_messages();
    echo $ok ? "Updated: $name\n" : 'NOT updated: ' . $name . '. ' . wp_strip_all_tags($why) . "\n";
};
foreach ($plugins as $file => $p) {
    if (!$all && !in_array("plugin:$file", $args, true)) continue;
    $skin = new WP_Ajax_Upgrader_Skin();
    $result = (new Plugin_Upgrader($skin))->bulk_upgrade([$file]);
    $report("$p->Name {$p->update->new_version}", is_array($result) ? ($result[$file] ?? false) : $result, $skin);
}
foreach ($themes as $slug => $t) {
    if (!$all && !in_array("theme:$slug", $args, true)) continue;
    $skin = new WP_Ajax_Upgrader_Skin();
    $result = (new Theme_Upgrader($skin))->bulk_upgrade([$slug]);
    $report($t->get('Name') . ' ' . $t->update['new_version'], is_array($result) ? ($result[$slug] ?? false) : $result, $skin);
}
if ($core && ($all || in_array('core', $args, true))) {
    $skin = new WP_Ajax_Upgrader_Skin();
    $report("WordPress $core->version", (new Core_Upgrader($skin))->upgrade($core), $skin);
}
exit($failed ? 1 : 0);
