import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/core/attachments/attachment_archive_builder.dart';

void main() {
  test('creates a real ZIP and reports the measured size change', () async {
    final root = await Directory.systemTemp.createTemp('celestial_zip_test_');
    addTearDown(() async {
      if (await root.exists()) await root.delete(recursive: true);
    });
    final first = File('${root.path}${Platform.pathSeparator}first.txt');
    final second = File('${root.path}${Platform.pathSeparator}second.txt');
    await first.writeAsBytes(List<int>.filled(256 * 1024, 0x41));
    await second.writeAsBytes(List<int>.filled(128 * 1024, 0x42));

    final result = await AttachmentArchiveBuilder.createZip(
      filePaths: [first.path, second.path],
      outputDirectory: root.path,
    );

    expect(await File(result.path).exists(), isTrue);
    final bytes = await File(result.path)
        .openRead(0, 4)
        .fold<List<int>>([], (all, chunk) => all..addAll(chunk));
    expect(bytes, [0x50, 0x4b, 0x03, 0x04]);
    expect(result.fileCount, 2);
    expect(result.originalBytes, 384 * 1024);
    expect(result.archiveBytes, greaterThan(0));
    expect(result.bytesSaved, greaterThan(0));
    expect(await first.length(), 256 * 1024);
    expect(await second.length(), 128 * 1024);
  });
}
