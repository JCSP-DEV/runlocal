<?php
// Written by RunLocal when phpMyAdmin was installed. Updates keep this file, so you can add your own options.
$cfg['blowfish_secret'] = hex2bin('@SECRET@');
$cfg['Servers'][1] = ['auth_type' => 'cookie', 'host' => 'localhost', 'AllowNoPassword' => false, 'AllowRoot' => false];
$cfg['AllowArbitraryServer'] = false;
$cfg['TempDir'] = __DIR__ . '/.tmp'; // nginx serves nothing from here, and only this user can enter it
$cfg['VersionCheck'] = false; // the panel tells you, and updates it
$cfg['SendErrorReports'] = 'never';
$cfg['PmaNoRelation_DisableWarning'] = true;
// The limits are the ones in the panel. Knowing them, an import that takes too long stops where it can be resumed.
$cfg['MemoryLimit'] = '0';
$cfg['ExecTimeLimit'] = (int) ini_get('max_execution_time');

// Guessing passwords: every sign-in comes through here. After 20 in ten minutes, that address has to wait.
if (isset($_POST['pma_username'])) {
    $file = fopen($cfg['TempDir'] . '/attempts', 'c+');
    flock($file, LOCK_EX);
    $attempts = array_filter(json_decode(stream_get_contents($file), true) ?: [], function ($a) { return $a[1] > time() - 600; });
    list($count, $since) = $attempts[$_SERVER['REMOTE_ADDR']] ?? [0, time()];
    $attempts[$_SERVER['REMOTE_ADDR']] = [$count + 1, $since];
    ftruncate($file, 0);
    rewind($file);
    fwrite($file, json_encode($attempts));
    fclose($file);
    if ($count >= 20) {
        http_response_code(429);
        exit('Too many attempts to sign in. Wait ten minutes and try again.');
    }
}
