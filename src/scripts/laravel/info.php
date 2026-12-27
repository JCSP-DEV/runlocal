<?php
// Runs as the app's user in the folder of its Laravel project. The project can print anything, so the answer goes after a mark.
if (!is_file('vendor/autoload.php')) { fwrite(STDERR, "Its dependencies are not installed: there is no vendor folder. Deploy it, or run composer install.\n"); exit(1); }
require 'vendor/autoload.php';
$app = require 'bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
$config = $app['config'];
$queue = $config['queue.default'];
$out = ['version' => $app->version(), 'env' => $app->environment(), 'debug' => (bool) $config['app.debug'], 'down' => $app->isDownForMaintenance(),
    'cached' => $app->configurationIsCached(), 'storage' => file_exists(public_path('storage')), 'queue' => $queue, 'pending' => null, 'waiting' => null, 'failed' => null, 'problem' => null];
// Without a database, or before the first migration, the rest is still worth showing.
try {
    $migrator = $app['migrator'];
    $files = $migrator->getMigrationFiles(array_merge([database_path('migrations')], $migrator->paths()));
    $out['pending'] = array_values(array_diff(array_keys($files), $migrator->repositoryExists() ? $migrator->getRepository()->getRan() : []));
} catch (Throwable $e) { $out['problem'] = $e->getMessage(); }
try { if ($queue !== 'sync') $out['waiting'] = $app['queue']->connection()->size(); } catch (Throwable $e) { }
try { $out['failed'] = count($app['queue.failer']->all()); } catch (Throwable $e) { }
echo "\n@runlocal@", json_encode($out, JSON_INVALID_UTF8_SUBSTITUTE), "\n";
