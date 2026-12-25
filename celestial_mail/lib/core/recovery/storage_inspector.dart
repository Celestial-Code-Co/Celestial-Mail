import 'dart:io';

import 'package:sqlite3/sqlite3.dart';

class StorageInspection {
  final String path;
  final String? databasePath;
  final int? databaseVersion;
  final int? accountCount;
  final int? messageCount;
  final List<String> accounts;
  final List<String> folders;
  final int storageBytes;
  final bool attachmentsFound;
  final bool archivesFound;
  final bool migrationIncomplete;
  final String integrity;
  final String compatibility;

  const StorageInspection({
    required this.path,
    required this.databasePath,
    required this.databaseVersion,
    required this.accountCount,
    required this.messageCount,
    required this.accounts,
    required this.folders,
    required this.storageBytes,
    required this.attachmentsFound,
    required this.archivesFound,
    required this.migrationIncomplete,
    required this.integrity,
    required this.compatibility,
  });

  bool get canOpen => compatibility == 'Compatible' && integrity == 'ok';
}

class StorageInspector {
  const StorageInspector._();

  static Future<String> createDatabaseBackup(
    StorageInspection inspection,
    String destinationDirectory,
  ) async {
    final sourcePath = inspection.databasePath;
    if (!inspection.canOpen || sourcePath == null) {
      throw StateError(
        'The selected database is not healthy and compatible enough to back up safely.',
      );
    }
    final destinationRoot = Directory(destinationDirectory).absolute;
    if (!await destinationRoot.exists()) {
      throw FileSystemException(
        'The selected backup directory does not exist.',
        destinationRoot.path,
      );
    }
    final destination = File(
      '${destinationRoot.path}${Platform.pathSeparator}celestial-mail-recovery-${DateTime.now().toUtc().millisecondsSinceEpoch}.db',
    );
    if (await destination.exists()) {
      throw FileSystemException(
        'The backup file already exists.',
        destination.path,
      );
    }

    Database? source;
    Database? backup;
    try {
      source = sqlite3.open(sourcePath, mode: OpenMode.readOnly);
      backup = sqlite3.open(destination.path);
      await source.backup(backup).drain<void>();
      final integrity = backup
          .select('PRAGMA integrity_check')
          .first
          .values
          .first;
      final version =
          backup.select('PRAGMA user_version').first.values.first as int;
      final accounts = backup
          .select('SELECT COUNT(*) AS count FROM accounts')
          .first['count'];
      final messages = backup
          .select('SELECT COUNT(*) AS count FROM messages')
          .first['count'];
      if (integrity != 'ok' ||
          version != inspection.databaseVersion ||
          accounts != inspection.accountCount ||
          messages != inspection.messageCount) {
        throw StateError(
          'The database backup did not pass integrity, version, account-count, and message-count verification.',
        );
      }
      return destination.path;
    } catch (error) {
      backup?.dispose();
      backup = null;
      if (await destination.exists()) await destination.delete();
      rethrow;
    } finally {
      source?.dispose();
      backup?.dispose();
    }
  }

  static Future<StorageInspection> inspect(String directoryPath) async {
    final root = Directory(directoryPath).absolute;
    if (!await root.exists()) {
      throw FileSystemException(
        'The selected storage directory does not exist.',
        root.path,
      );
    }

    final dataDatabase = File(
      '${root.path}${Platform.pathSeparator}Data${Platform.pathSeparator}celestial_mail.db',
    );
    final rootDatabase = File(
      '${root.path}${Platform.pathSeparator}celestial_mail.db',
    );
    final activeCstPointer = File(
      '${root.path}${Platform.pathSeparator}Data${Platform.pathSeparator}.cst_active_path',
    );
    File? activeCstFile;
    if (await activeCstPointer.exists()) {
      final pointed = (await activeCstPointer.readAsString()).trim();
      if (pointed.isNotEmpty && pointed.toLowerCase().endsWith('.cst')) {
        final candidate = File(pointed);
        if (await candidate.exists()) activeCstFile = candidate;
      }
    }
    activeCstFile ??= () {
      final defaultCst = File(
        '${root.path}${Platform.pathSeparator}Data${Platform.pathSeparator}celestial_mail.cst',
      );
      return defaultCst.existsSync() ? defaultCst : null;
    }();
    final database = await dataDatabase.exists()
        ? dataDatabase
        : await rootDatabase.exists()
        ? rootDatabase
        : null;
    final bytes = await _directorySize(root);
    final attachmentsFound = await _firstExistingDirectory(root, const [
      'Attachments',
      'attachments',
    ]);
    final archivesFound = await _firstExistingDirectory(root, const [
      'Archives',
      'Archive',
      'Backups',
    ]);
    final migrationIncomplete = await _hasMigrationArtifacts(root);

    if (activeCstFile != null) {
      final cstBytes = await activeCstFile.readAsBytes();
      final validMagic = cstBytes.length >= 64 &&
          cstBytes[0] == 0x43 && // 'C'
          cstBytes[1] == 0x53 && // 'S'
          cstBytes[2] == 0x54 && // 'T'
          cstBytes[3] == 0x31; // '1'
      return StorageInspection(
        path: root.path,
        databasePath: activeCstFile.path,
        databaseVersion: validMagic ? cstBytes[8] : null,
        accountCount: null,
        messageCount: null,
        accounts: const [],
        folders: const [],
        storageBytes: bytes,
        attachmentsFound: attachmentsFound,
        archivesFound: archivesFound,
        migrationIncomplete: migrationIncomplete,
        integrity: validMagic
            ? 'ok (encrypted .cst envelope; open app to verify AEAD tag)'
            : 'Invalid .cst header signature',
        compatibility: validMagic
            ? 'Compatible'
            : 'Corrupt or unrecognized .cst container',
      );
    }

    if (database == null) {
      return StorageInspection(
        path: root.path,
        databasePath: null,
        databaseVersion: null,
        accountCount: null,
        messageCount: null,
        accounts: const [],
        folders: const [],
        storageBytes: bytes,
        attachmentsFound: attachmentsFound,
        archivesFound: archivesFound,
        migrationIncomplete: migrationIncomplete,
        integrity: 'Not checked',
        compatibility: 'Database missing',
      );
    }

    Database? connection;
    try {
      connection = sqlite3.open(database.path, mode: OpenMode.readOnly);
      final integrity = connection
          .select('PRAGMA integrity_check')
          .first
          .values
          .first;
      final version =
          connection.select('PRAGMA user_version').first.values.first as int;
      final tables = connection
          .select("SELECT name FROM sqlite_master WHERE type = 'table'")
          .map((row) => row['name'] as String)
          .toSet();
      const requiredTables = {'accounts', 'folders', 'messages'};
      final missingTables = requiredTables.difference(tables);
      final missingColumns = <String>[];
      const requiredColumns = <String, Set<String>>{
        'accounts': {'email'},
        'folders': {'name', 'server_path'},
        'messages': {'id'},
      };
      for (final entry in requiredColumns.entries) {
        if (!tables.contains(entry.key)) continue;
        final columns = connection
            .select('PRAGMA table_info(${entry.key})')
            .map((row) => row['name'] as String)
            .toSet();
        missingColumns.addAll(
          entry.value
              .difference(columns)
              .map((column) => '${entry.key}.$column'),
        );
      }
      if (missingTables.isNotEmpty ||
          missingColumns.isNotEmpty ||
          version > 3) {
        final schemaIssues = <String>[
          if (missingTables.isNotEmpty)
            'missing tables ${missingTables.join(', ')}',
          if (missingColumns.isNotEmpty)
            'missing columns ${missingColumns.join(', ')}',
          if (version > 3)
            'database version $version is newer than supported version 3',
        ];
        return StorageInspection(
          path: root.path,
          databasePath: database.path,
          databaseVersion: version,
          accountCount: null,
          messageCount: null,
          accounts: const [],
          folders: const [],
          storageBytes: bytes,
          attachmentsFound: attachmentsFound,
          archivesFound: archivesFound,
          migrationIncomplete: migrationIncomplete,
          integrity: integrity.toString(),
          compatibility: 'Incompatible schema; ${schemaIssues.join('; ')}',
        );
      }

      final accountCount =
          connection
                  .select('SELECT COUNT(*) AS count FROM accounts')
                  .first['count']
              as int;
      final messageCount =
          connection
                  .select('SELECT COUNT(*) AS count FROM messages')
                  .first['count']
              as int;
      final accountRows = connection.select(
        'SELECT email FROM accounts ORDER BY email LIMIT 100',
      );
      final folderRows = connection.select(
        'SELECT server_path FROM folders ORDER BY server_path LIMIT 200',
      );
      return StorageInspection(
        path: root.path,
        databasePath: database.path,
        databaseVersion: version,
        accountCount: accountCount,
        messageCount: messageCount,
        accounts: accountRows.map((row) => row['email'] as String).toList(),
        folders: folderRows
            .map((row) => row['server_path'] as String)
            .toSet()
            .toList(),
        storageBytes: bytes,
        attachmentsFound: attachmentsFound,
        archivesFound: archivesFound,
        migrationIncomplete: migrationIncomplete,
        integrity: integrity.toString(),
        compatibility: integrity == 'ok'
            ? 'Compatible'
            : 'Integrity check failed',
      );
    } on SqliteException catch (error) {
      return StorageInspection(
        path: root.path,
        databasePath: database.path,
        databaseVersion: null,
        accountCount: null,
        messageCount: null,
        accounts: const [],
        folders: const [],
        storageBytes: bytes,
        attachmentsFound: attachmentsFound,
        archivesFound: archivesFound,
        migrationIncomplete: migrationIncomplete,
        integrity: 'Could not be checked: $error',
        compatibility: 'Database could not be opened safely',
      );
    } finally {
      connection?.dispose();
    }
  }

  static Future<int> _directorySize(Directory root) async {
    var total = 0;
    await for (final entity in root.list(recursive: true, followLinks: false)) {
      if (entity is File) total += await entity.length();
    }
    return total;
  }

  static Future<bool> _firstExistingDirectory(
    Directory root,
    List<String> names,
  ) async {
    for (final name in names) {
      if (await Directory('${root.path}${Platform.pathSeparator}$name')
          .exists()) {
        return true;
      }
    }
    return false;
  }

  static Future<bool> _hasMigrationArtifacts(Directory root) async {
    final knownArtifacts = [
      '.celestial-mail-migration-v1',
      '.celestial-mail-storage-migration-v2.stage',
      '.celestial-mail-storage-migration-v2',
      '.cm-v2.stage',
      'Data${Platform.pathSeparator}.celestial-storage-migration-v2.json',
      'Data${Platform.pathSeparator}.celestial-mail-migration-v1',
    ];
    for (final name in knownArtifacts) {
      if (await File('${root.path}${Platform.pathSeparator}$name').exists() ||
          await Directory('${root.path}${Platform.pathSeparator}$name')
              .exists()) {
        return true;
      }
    }
    return false;
  }
}
