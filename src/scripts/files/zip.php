<?php
// zip.php NAME.zip ITEM... : packs items of the current folder. Runs as the app's user.
[, $target, $items] = [$argv[0], $argv[1], array_slice($argv, 2)];
if (file_exists($target)) { fwrite(STDERR, "$target already exists. Choose another name.\n"); exit(1); }
$zip = new ZipArchive();
if ($zip->open($target, ZipArchive::CREATE) !== true) { fwrite(STDERR, "Cannot create $target here.\n"); exit(1); }
$links = 0;
$add = function (string $path) use (&$add, &$links, $zip) {
    if (is_link($path)) { $links++; return; } // it could lead anywhere
    if (is_dir($path)) {
        $zip->addEmptyDir($path);
        foreach (array_diff(scandir($path) ?: [], ['.', '..']) as $name) $add("$path/$name");
        $entry = "$path/";
    } else {
        if (!is_readable($path) || !$zip->addFile($path, $path)) { fwrite(STDERR, "Cannot read $path\n"); exit(1); }
        $entry = $path;
    }
    $zip->setExternalAttributesName($entry, ZipArchive::OPSYS_UNIX, fileperms($path) << 16);
};
foreach ($items as $item) $add($item);
$count = $zip->numFiles;
if (!$zip->close()) { fwrite(STDERR, "The archive could not be written: is the disk full?\n"); exit(1); }
echo "$target: $count items.", $links ? " $links links were left out." : '', "\n";
