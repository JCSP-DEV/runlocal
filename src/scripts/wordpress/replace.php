<?php
// Usage: php wp-replace.php <new address> <old domain>... In a WordPress folder, changes the old domains
// for the new one in the whole database, keeping PHP's serialized data valid (it stores text lengths).
function swap(string $text, array $old, string $new): string {
    [$scheme, $host] = explode('://', $new);
    $domains = implode('|', array_map('preg_quote', $old));
    return preg_replace_callback('~(https?:)?(\\\\?/\\\\?/)(?:' . $domains . ')(?![A-Za-z0-9-]|\.[A-Za-z0-9])~i',
        fn($m) => ($m[1] === '' ? '' : "$scheme:") . $m[2] . $host, $text) ?? $text;
}

function replace(string $text, array $old, string $new): string {
    if (!preg_match('/^(?:[aOC]:\d+:|s:\d+:")/', $text)) return swap($text, $old, $new);
    $out = '';
    for ($i = 0, $end = strlen($text); $i < $end;) {
        if (preg_match('/\Gs:(\d+):"/', $text, $m, 0, $i)) {
            $start = $i + strlen($m[0]);
            if (substr($text, $start + (int) $m[1], 2) !== '";') return swap($text, $old, $new); // it only looked serialized
            $inner = replace(substr($text, $start, (int) $m[1]), $old, $new);
            $out .= 's:' . strlen($inner) . ':"' . $inner . '";';
            $i = $start + (int) $m[1] + 2;
        } elseif (preg_match('/\G(?:[aC]:\d+:\{|O:\d+:"[^"]*":\d+:\{|E:\d+:"[^"]*";|[ibdrR]:[^;]*;|N;|\})/', $text, $m, 0, $i)) {
            $out .= $m[0];
            $i += strlen($m[0]);
        } else {
            return swap($text, $old, $new);
        }
    }
    return $out;
}

if (($argv[1] ?? '') === '--test') {
    $in = ['u' => 'http://old.com/a', 'n' => ['j' => '"http:\/\/old.com\/x"', 's' => serialize(['//old.com', 'ñ http://old.com'])], 'k' => 'http://old.com.au http://notold.com me@old.com', 'i' => 5, 'z' => null, 'f' => 1.5, 'b' => true];
    $got = unserialize(replace(serialize($in), ['old.com', 'www.old.com'], 'https://new.example.org'));
    $want = ['u' => 'https://new.example.org/a', 'n' => ['j' => '"https:\/\/new.example.org\/x"', 's' => serialize(['//new.example.org', 'ñ https://new.example.org'])]] + $in;
    if ($got !== $want || replace('see http://WWW.old.com', ['old.com', 'www.old.com'], 'http://n') !== 'see http://n') { var_dump($got); exit(1); }
    exit(0);
}

// wp-config.php ends by loading WordPress from ABSPATH: an empty file there leaves only its settings.
$stub = getenv('RUNLOCAL_PRIVATE') . '/tmp/wp-stub/';
@mkdir($stub, 0700, true);
file_put_contents($stub . 'wp-settings.php', '<?php');
define('ABSPATH', $stub);
$old = array_slice($argv, 2);
$new = $argv[1];
error_reporting(E_ERROR);
require getcwd() . '/wp-config.php';
mysqli_report(MYSQLI_REPORT_ERROR | MYSQLI_REPORT_STRICT);
$db = new mysqli(DB_HOST, DB_USER, DB_PASSWORD, DB_NAME);
$db->set_charset('utf8mb4');
$id = fn($name) => '`' . str_replace('`', '``', $name) . '`';
$changed = 0;
$run = function ($sql, $values) use ($db) { // execute_query needs PHP 8.2
    $s = $db->prepare($sql);
    $s->bind_param(str_repeat('s', count($values)), ...$values);
    $s->execute();
    return $s->get_result();
};
foreach ($db->query("SHOW FULL TABLES WHERE Table_type = 'BASE TABLE'")->fetch_all() as [$table]) {
    $keys = $texts = [];
    foreach ($db->query("SHOW COLUMNS FROM {$id($table)}") as $c) {
        if ($c['Key'] === 'PRI') $keys[] = $c['Field'];
        elseif (preg_match('/char|text|json/i', $c['Type'])) $texts[] = $c['Field'];
    }
    if (!$texts) continue;
    if (!$keys) { echo "Skipped $table: it has no primary key\n"; continue; }
    $like = [];
    foreach ($texts as $c) foreach ($old as $o) $like[] = "{$id($c)} LIKE '%" . $db->real_escape_string($o) . "%'";
    $list = implode(',', array_map($id, $keys));
    $match = implode(' AND ', array_map(fn($k) => "{$id($k)} = ?", $keys));
    foreach ($db->query("SELECT $list FROM {$id($table)} WHERE " . implode(' OR ', $like))->fetch_all() as $key) {
        $row = $run('SELECT ' . implode(',', array_map($id, $texts)) . " FROM {$id($table)} WHERE $match", $key)->fetch_assoc();
        $set = [];
        foreach ($row ?? [] as $c => $v) {
            if ($v !== null && ($w = replace($v, $old, $new)) !== $v) $set[$c] = $w;
        }
        if (!$set) continue;
        $run("UPDATE {$id($table)} SET " . implode(',', array_map(fn($c) => "{$id($c)} = ?", array_keys($set))) . " WHERE $match", [...array_values($set), ...$key]);
        $changed++;
    }
}
echo "Domain changed in $changed database rows\n";
