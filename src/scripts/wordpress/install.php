<?php
// Installs WordPress from the command line before it goes live, so nobody can get to the web installer first.
$in = json_decode(stream_get_contents(STDIN), true);
$export = fn($v) => var_export($v, true);
$config = "<?php\n";
foreach (['DB_NAME' => $in['db'], 'DB_USER' => $in['db_user'], 'DB_PASSWORD' => $in['db_pass'], 'DB_HOST' => 'localhost', 'DB_CHARSET' => 'utf8mb4', 'DB_COLLATE' => ''] as $k => $v) {
    $config .= "define('$k', {$export($v)});\n";
}
foreach (['AUTH_KEY', 'SECURE_AUTH_KEY', 'LOGGED_IN_KEY', 'NONCE_KEY', 'AUTH_SALT', 'SECURE_AUTH_SALT', 'LOGGED_IN_SALT', 'NONCE_SALT'] as $k) {
    $config .= "define('$k', '" . bin2hex(random_bytes(32)) . "');\n";
}
$config .= "\$table_prefix = 'wp_';\n"
    . "// RunLocal's nginx config always sends the real domain here, whatever the visitor asks for.\n"
    . "define('WP_HOME', (!empty(\$_SERVER['HTTPS']) ? 'https://' : 'http://') . (\$_SERVER['HTTP_HOST'] ?? {$export($in['domain'])}));\n"
    . "define('WP_SITEURL', WP_HOME);\n"
    . "define('WP_AUTO_UPDATE_CORE', 'minor');\n"
    . "define('DISABLE_WP_CRON', true); // a cron job of the panel runs it every five minutes\n"
    . "if (!defined('ABSPATH')) define('ABSPATH', __DIR__ . '/');\n"
    . "require_once ABSPATH . 'wp-settings.php';\n";
file_put_contents('wp-config.php', $config);
chmod('wp-config.php', 0640);

define('WP_INSTALLING', true);
function wp_new_blog_notification() {}
require getcwd() . '/wp-load.php';
require ABSPATH . 'wp-admin/includes/upgrade.php';
$result = wp_install($in['title'], $in['user'], $in['email'], true, '', wp_slash($in['password']));
if (is_wp_error($result) || !is_blog_installed()) {
    fwrite(STDERR, "WordPress could not be installed.\n");
    exit(1);
}
echo "WordPress $wp_version installed\n";
