import 'dart:convert';
import 'dart:io';

class AttachmentArchiveResult {
  final String path;
  final int originalBytes;
  final int archiveBytes;
  final int fileCount;

  const AttachmentArchiveResult({
    required this.path,
    required this.originalBytes,
    required this.archiveBytes,
    required this.fileCount,
  });

  int get bytesSaved => originalBytes - archiveBytes;

  double get percentSaved =>
      originalBytes == 0 ? 0 : bytesSaved * 100 / originalBytes;
}

/// Packages multiple existing files into a ZIP using Windows' built-in .NET
/// compression APIs. Inputs are streamed and left untouched.
class AttachmentArchiveBuilder {
  static const _powershellScript = r'''
param([string]$PathsJson, [string]$Destination)
$ErrorActionPreference = 'Stop'
$archive = $null
$stream = $null
try {
  Add-Type -AssemblyName System.IO.Compression
  $paths = [System.IO.File]::ReadAllText($PathsJson) | ConvertFrom-Json
  $stream = [System.IO.File]::Open(
    $Destination,
    [System.IO.FileMode]::CreateNew,
    [System.IO.FileAccess]::Write,
    [System.IO.FileShare]::None
  )
  $archive = [System.IO.Compression.ZipArchive]::new(
    $stream,
    [System.IO.Compression.ZipArchiveMode]::Create,
    $false
  )
  $index = 0
  foreach ($path in $paths) {
    $index++
    $entryName = '{0:D3}_{1}' -f $index, [System.IO.Path]::GetFileName($path)
    $entry = $archive.CreateEntry(
      $entryName,
      [System.IO.Compression.CompressionLevel]::Optimal
    )
    $source = [System.IO.File]::OpenRead($path)
    $target = $entry.Open()
    try {
      $source.CopyTo($target)
    }
    finally {
      $target.Dispose()
      $source.Dispose()
    }
  }
}
catch {
  [Console]::Error.WriteLine($_.Exception.Message)
  exit 1
}
finally {
  if ($null -ne $archive) { $archive.Dispose() }
  if ($null -ne $stream) { $stream.Dispose() }
}
''';

  static Future<AttachmentArchiveResult> createZip({
    required List<String> filePaths,
    required String outputDirectory,
  }) async {
    if (!Platform.isWindows) {
      throw UnsupportedError('ZIP creation is currently supported on Windows.');
    }
    if (filePaths.length < 2) {
      throw ArgumentError('Select at least two attachments to create a ZIP.');
    }

    var originalBytes = 0;
    for (final path in filePaths) {
      final file = File(path);
      if (!await file.exists()) {
        throw FileSystemException('Attachment file no longer exists', path);
      }
      originalBytes += await file.length();
    }

    final output = Directory(outputDirectory);
    await output.create(recursive: true);
    final stamp = DateTime.now().toUtc().microsecondsSinceEpoch;
    final workDirectory = Directory(
      '${output.path}${Platform.pathSeparator}attachments_$stamp',
    );
    await workDirectory.create();
    final zipPath =
        '${workDirectory.path}${Platform.pathSeparator}'
        'celestial_attachments_$stamp.zip';
    final scriptPath =
        '${workDirectory.path}${Platform.pathSeparator}'
        '.celestial_zip_$stamp.ps1';
    final inputPath =
        '${workDirectory.path}${Platform.pathSeparator}'
        '.celestial_zip_$stamp.json';
    var completed = false;

    try {
      await File(scriptPath).writeAsString(_powershellScript, flush: true);
      await File(inputPath).writeAsString(jsonEncode(filePaths), flush: true);
      final result = await Process.run('powershell.exe', [
        '-NoProfile',
        '-NonInteractive',
        '-ExecutionPolicy',
        'Bypass',
        '-File',
        scriptPath,
        inputPath,
        zipPath,
      ], runInShell: false);
      if (result.exitCode != 0) {
        final detail = result.stderr.toString().trim();
        throw ProcessException(
          'powershell.exe',
          const [],
          detail.isEmpty ? 'Could not create ZIP archive.' : detail,
          result.exitCode,
        );
      }
      final archiveBytes = await File(zipPath).length();
      completed = true;
      return AttachmentArchiveResult(
        path: zipPath,
        originalBytes: originalBytes,
        archiveBytes: archiveBytes,
        fileCount: filePaths.length,
      );
    } finally {
      await File(scriptPath).delete().catchError((_) => File(scriptPath));
      await File(inputPath).delete().catchError((_) => File(inputPath));
      if (!completed && await workDirectory.exists()) {
        await workDirectory.delete(recursive: true);
      }
    }
  }
}
