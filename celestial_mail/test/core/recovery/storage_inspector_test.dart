import 'dart:io';

import 'package:celestial_mail/core/recovery/storage_inspector.dart';
import 'package:sqlite3/sqlite3.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late Directory temporaryDirectory;

  setUp(() async {
    temporaryDirectory = await Directory.systemTemp.createTemp(
      'celestial-storage-inspector-',
    );
  });

  tearDown(() async {
    await temporaryDirectory.delete(recursive: true);
  });

  test(
    'reports an absent database without treating the folder as storage',
    () async {
      final inspection = await StorageInspector.inspect(
        temporaryDirectory.path,
      );

      expect(inspection.databasePath, isNull);
      expect(inspection.compatibility, 'Database missing');
      expect(inspection.canOpen, isFalse);
    },
  );

  test('reads a valid existing profile without changing it', () async {
    final data = Directory('${temporaryDirectory.path}\\Data')
      ..createSync(recursive: true);
    final databasePath = '${data.path}\\celestial_mail.db';
    final db = sqlite3.open(databasePath);
    db.execute('PRAGMA user_version = 3');
    db.execute('CREATE TABLE accounts (email TEXT NOT NULL)');
    db.execute(
      'CREATE TABLE folders (name TEXT NOT NULL, server_path TEXT NOT NULL)',
    );
    db.execute('CREATE TABLE messages (id TEXT NOT NULL)');
    db.execute("INSERT INTO accounts VALUES ('mail@example.com')");
    db.execute("INSERT INTO folders VALUES ('Inbox', 'Inbox')");
    db.execute("INSERT INTO messages VALUES ('message-1')");
    db.dispose();
    Directory('${temporaryDirectory.path}\\Attachments').createSync();
    Directory('${temporaryDirectory.path}\\Archives').createSync();

    final inspection = await StorageInspector.inspect(temporaryDirectory.path);

    expect(inspection.databaseVersion, 3);
    expect(inspection.accountCount, 1);
    expect(inspection.messageCount, 1);
    expect(inspection.accounts, ['mail@example.com']);
    expect(inspection.folders, ['Inbox']);
    expect(inspection.attachmentsFound, isTrue);
    expect(inspection.archivesFound, isTrue);
    expect(inspection.canOpen, isTrue);
    expect(File(databasePath).existsSync(), isTrue);
  });

  test('identifies incomplete migration artifacts', () async {
    File(
      '${temporaryDirectory.path}\\.celestial-mail-storage-migration-v2.stage',
    ).writeAsStringSync('staged');

    final inspection = await StorageInspector.inspect(temporaryDirectory.path);

    expect(inspection.migrationIncomplete, isTrue);
  });

  test(
    'creates and verifies a SQLite-safe backup without changing source',
    () async {
      final data = Directory('${temporaryDirectory.path}\\Data')
        ..createSync(recursive: true);
      final databasePath = '${data.path}\\celestial_mail.db';
      final db = sqlite3.open(databasePath);
      db.execute('PRAGMA user_version = 3');
      db.execute('CREATE TABLE accounts (email TEXT NOT NULL)');
      db.execute(
        'CREATE TABLE folders (name TEXT NOT NULL, server_path TEXT NOT NULL)',
      );
      db.execute('CREATE TABLE messages (id TEXT NOT NULL)');
      db.execute("INSERT INTO accounts VALUES ('mail@example.com')");
      db.execute("INSERT INTO folders VALUES ('Inbox', 'Inbox')");
      db.execute("INSERT INTO messages VALUES ('message-1')");
      db.dispose();
      final backupDirectory = Directory('${temporaryDirectory.path}\\Backups')
        ..createSync();
      final inspection = await StorageInspector.inspect(
        temporaryDirectory.path,
      );

      final backupPath = await StorageInspector.createDatabaseBackup(
        inspection,
        backupDirectory.path,
      );

      final backup = sqlite3.open(backupPath, mode: OpenMode.readOnly);
      expect(backup.select('PRAGMA integrity_check').first.values.first, 'ok');
      expect(
        backup.select('SELECT COUNT(*) AS count FROM messages').first['count'],
        1,
      );
      backup.dispose();
      expect(File(databasePath).existsSync(), isTrue);
      expect(File(backupPath).existsSync(), isTrue);
    },
  );

  test('rejects invalid SQLite data with an actionable status', () async {
    final data = Directory('${temporaryDirectory.path}\\Data')
      ..createSync(recursive: true);
    File('${data.path}\\celestial_mail.db').writeAsStringSync('not a database');

    final inspection = await StorageInspector.inspect(temporaryDirectory.path);

    expect(inspection.compatibility, 'Database could not be opened safely');
    expect(inspection.integrity, contains('Could not be checked'));
    expect(inspection.canOpen, isFalse);
  });
}
