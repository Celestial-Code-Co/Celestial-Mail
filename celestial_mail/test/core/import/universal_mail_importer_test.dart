import 'dart:io';

import 'package:celestial_mail/core/import/universal_mail_importer.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late Directory tempDirectory;

  setUp(() {
    tempDirectory = Directory.systemTemp.createTempSync(
      'celestial-import-test-',
    );
  });

  tearDown(() {
    tempDirectory.deleteSync(recursive: true);
  });

  test('previews MBOX message and folder counts', () async {
    final file = File(
      '${tempDirectory.path}${Platform.pathSeparator}Inbox.mbox',
    );
    file.writeAsStringSync(
      'From first@example.com Sat Jan 01 00:00:00 2022\r\n'
      'Subject: First\r\n\r\nFirst body\r\n'
      'From second@example.com Sun Jan 02 00:00:00 2022\r\n'
      'Subject: Second\r\n\r\nSecond body\r\n',
    );

    final preview = await const UniversalMailImporter(UniversalImportKind.mbox)
        .scanPreview(file.path);

    expect(preview.messageCount, 2);
    expect(preview.folderCount, 1);
    expect(preview.warnings, isEmpty);
  });

  test('groups Apple EMLX messages under their exported mailbox', () async {
    final messages = Directory(
      '${tempDirectory.path}${Platform.pathSeparator}Inbox.mbox'
      '${Platform.pathSeparator}Messages',
    )..createSync(recursive: true);
    final body = 'From: reader@example.com\r\nSubject: Hi\r\n\r\nBody';
    File('${messages.path}${Platform.pathSeparator}1.emlx')
        .writeAsStringSync('${body.length}\n$body');

    final preview = await const UniversalMailImporter(
      UniversalImportKind.appleMail,
    ).scanPreview(tempDirectory.path);

    expect(preview.messageCount, 1);
    expect(preview.folderCount, 1);
    expect(preview.warnings, contains(contains('Apple Mail accounts')));
  });

  test('recognizes Maildir cur and new messages in one folder', () async {
    final cur = Directory('${tempDirectory.path}${Platform.pathSeparator}cur')
      ..createSync();
    final newMessages = Directory(
      '${tempDirectory.path}${Platform.pathSeparator}new',
    )..createSync();
    const message = 'From: reader@example.com\nSubject: Hi\n\nBody';
    File('${cur.path}${Platform.pathSeparator}1:2,S')
        .writeAsStringSync(message);
    File('${newMessages.path}${Platform.pathSeparator}2')
        .writeAsStringSync(message);

    final preview = await const UniversalMailImporter(
      UniversalImportKind.maildir,
    ).scanPreview(tempDirectory.path);

    expect(preview.messageCount, 2);
    expect(preview.folderCount, 1);
  });

  test('reports unsupported PST files without opening them', () async {
    final file = File(
      '${tempDirectory.path}${Platform.pathSeparator}archive.pst',
    )..writeAsBytesSync(const [0, 1, 2, 3]);

    final preview = await const UniversalMailImporter(
      UniversalImportKind.outlook,
    ).scanPreview(file.path);

    expect(preview.messageCount, 0);
    expect(preview.unsupportedFormats, contains('.PST'));
    expect(preview.warnings.join(' '), contains('Export messages'));
  });
}
