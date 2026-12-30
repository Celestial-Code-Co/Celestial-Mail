import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import '../rust/native_mail_service.dart';
import 'mail_client_importer.dart';

enum UniversalImportKind {
  outlook,
  thunderbird,
  emClient,
  windowsMail,
  appleMail,
  mbox,
  eml,
  maildir,
  imap,
}

class UniversalMailImporter implements MailClientImporter {
  final UniversalImportKind kind;

  const UniversalMailImporter(this.kind);

  static const _names = <UniversalImportKind, String>{
    UniversalImportKind.outlook: 'Microsoft Outlook',
    UniversalImportKind.thunderbird: 'Mozilla Thunderbird',
    UniversalImportKind.emClient: 'eM Client',
    UniversalImportKind.windowsMail: 'Windows Mail / Outlook for Windows',
    UniversalImportKind.appleMail: 'Apple Mail exports',
    UniversalImportKind.mbox: 'Generic MBOX files',
    UniversalImportKind.eml: 'Generic EML files',
    UniversalImportKind.maildir: 'Generic Maildir',
    UniversalImportKind.imap: 'Existing IMAP account',
  };

  @override
  String get id => kind.name;

  @override
  String get clientName => _names[kind]!;

  @override
  String get description => switch (kind) {
    UniversalImportKind.outlook => 'Imports Outlook mail exported as EML or MBOX. PST/OST files require export to a supported format first.',
    UniversalImportKind.thunderbird => 'Imports Thunderbird mbox folders and Maildir messages. Credentials and unsupported preferences are not imported.',
    UniversalImportKind.emClient => 'eM Client data is read-only; only locally extractable mail data is imported.',
    UniversalImportKind.windowsMail => 'Imports exported EML/MBOX data. Windows Mail internal stores are not modified.',
    UniversalImportKind.appleMail =>
      'Imports Apple Mail MBOX exports and .emlx messages.',
    UniversalImportKind.mbox => 'Imports RFC 4155 MBOX files, preserving message content and MIME attachments.',
    UniversalImportKind.eml =>
      'Imports RFC 5322 EML messages and MIME attachments.',
    UniversalImportKind.maildir =>
      'Imports messages from Maildir cur/new folders and preserves seen flags.',
    UniversalImportKind.imap => 'Use an already configured IMAP account and synchronize it; credentials are never copied.',
  };

  @override
  Future<List<String>> detectDataPaths() async {
    final candidates = <String>[];
    final appData = Platform.environment['APPDATA'];
    final localAppData = Platform.environment['LOCALAPPDATA'];
    final home =
        Platform.environment['HOME'] ?? Platform.environment['USERPROFILE'];

    switch (kind) {
      case UniversalImportKind.thunderbird:
        if (appData != null) {
          final profiles = File('$appData\\Thunderbird\\profiles.ini');
          if (await profiles.exists()) {
            candidates.addAll(await _readThunderbirdProfiles(profiles));
          }
        }
        break;
      case UniversalImportKind.outlook:
        if (home != null) candidates.add('$home\\Documents\\Outlook Files');
        if (appData != null) candidates.add('$appData\\Microsoft\\Outlook');
        break;
      case UniversalImportKind.windowsMail:
        if (localAppData != null) {
          candidates.add(
            '$localAppData\\Packages\\microsoft.windowscommunicationsapps_8wekyb3d8bbwe\\LocalState',
          );
        }
        break;
      case UniversalImportKind.appleMail:
        if (home != null) candidates.add('$home\\Library\\Mail');
        break;
      case UniversalImportKind.maildir:
      case UniversalImportKind.mbox:
      case UniversalImportKind.eml:
      case UniversalImportKind.emClient:
        break;
      case UniversalImportKind.imap:
        final accounts = await NativeMailService.instance.getAccounts();
        return accounts
            .where(
              (account) =>
                  account.isActive &&
                  account.hasCredentials &&
                  account.incomingProtocol.toLowerCase() == 'imap',
            )
            .map((account) => '${account.id}|${account.emailAddress}')
            .toList();
    }

    final existing = <String>[];
    for (final path in candidates.toSet()) {
      if (await FileSystemEntity.type(path) != FileSystemEntityType.notFound) {
        existing.add(path);
      }
    }
    return existing;
  }

  static Future<List<String>> _readThunderbirdProfiles(File profilesIni) async {
    final text = await profilesIni.readAsString();
    final profiles = <String>[];
    String? profilePath;
    bool relative = true;

    void addCurrent() {
      final path = profilePath?.trim();
      if (path == null || path.isEmpty) return;
      final resolved = relative
          ? '${profilesIni.parent.path}${Platform.pathSeparator}$path'
          : path;
      if (Directory(resolved).existsSync()) profiles.add(resolved);
    }

    for (final line in const LineSplitter().convert(text)) {
      final trimmed = line.trim();
      if (trimmed.startsWith('[')) {
        addCurrent();
        profilePath = null;
        relative = true;
      } else if (trimmed.startsWith('Path=')) {
        profilePath = trimmed.substring('Path='.length);
      } else if (trimmed.startsWith('IsRelative=')) {
        relative = trimmed.substring('IsRelative='.length).trim() != '0';
      }
    }
    addCurrent();
    return profiles.toSet().toList();
  }

  @override
  Future<ImportPreview> scanPreview(String sourcePath) async {
    if (kind == UniversalImportKind.imap) {
      final accountId = sourcePath.split('|').first;
      final accounts = await NativeMailService.instance.getAccounts();
      final matches = accounts.where((account) => account.id == accountId);
      final account = matches.isEmpty ? null : matches.first;
      if (account == null || !account.isActive || !account.hasCredentials) {
        return ImportPreview(
          clientName: clientName,
          sourcePath: sourcePath,
          warnings: const ['Select an active, credentialed IMAP account.'],
        );
      }
      return ImportPreview(
        clientName: clientName,
        sourcePath: sourcePath,
        accountCount: 1,
        warnings: [
          'This synchronizes the configured account "${account.emailAddress}" into its existing local mailbox; it does not duplicate the account or copy credentials.',
        ],
      );
    }
    final plan = await _buildPlan(sourcePath);
    final messageCount = plan.sources.fold<int>(
      0,
      (total, source) => total + source.messageCount,
    );
    final folders = plan.sources.map((source) => source.folderPath).toSet();
    return ImportPreview(
      clientName: clientName,
      sourcePath: sourcePath,
      folderCount: folders.length,
      messageCount: messageCount,
      warnings: plan.warnings,
      settingsAvailable: false,
      unsupportedFormats: plan.unsupportedFormats,
    );
  }

  Future<_ImportPlan> _buildPlan(String sourcePath) async {
    final warnings = <String>[];
    final unsupported = <String>[];
    final root = FileSystemEntity.typeSync(sourcePath);
    if (root == FileSystemEntityType.notFound) {
      return _ImportPlan(
        sources: const [],
        warnings: ['The selected source path does not exist.'],
        unsupportedFormats: const [],
      );
    }
    if (root == FileSystemEntityType.file) {
      final file = File(sourcePath);
      final extension = _extension(file.path);
      if (_isUnsupportedExtension(extension)) {
        unsupported.add(extension.toUpperCase());
        warnings.add(_unsupportedMessage(extension));
        return _ImportPlan(
          sources: const [],
          warnings: warnings,
          unsupportedFormats: unsupported,
        );
      }
      final source = await _sourceForFile(file, file.parent.path, warnings);
      if (source != null) {
        return _ImportPlan(
          sources: [source],
          warnings: warnings,
          unsupportedFormats: unsupported,
        );
      }
      warnings.add(
        'This file is not a supported EML, MBOX, Maildir, or Apple .emlx source.',
      );
      return _ImportPlan(
        sources: const [],
        warnings: warnings,
        unsupportedFormats: unsupported,
      );
    }

    final directory = Directory(sourcePath);
    final maildirSources = await _maildirSources(directory, sourcePath);
    if (maildirSources.isNotEmpty) {
      return _ImportPlan(
        sources: maildirSources,
        warnings: warnings,
        unsupportedFormats: unsupported,
      );
    }

    final sources = <_MailSource>[];
    await for (final entity in directory.list(
      recursive: true,
      followLinks: false,
    )) {
      if (entity is! File) continue;
      final extension = _extension(entity.path);
      if (_isUnsupportedExtension(extension)) {
        unsupported.add(extension.toUpperCase());
        continue;
      }
      final source = await _sourceForFile(entity, sourcePath, warnings);
      if (source != null) sources.add(source);
    }

    if (unsupported.isNotEmpty) {
      warnings.add(
        'Some detected files are proprietary and were not opened. Export them as EML or MBOX and select the exported files.',
      );
    }
    if (sources.isEmpty) {
      if (kind == UniversalImportKind.outlook) {
        warnings.add(
          'PST and OST are not imported directly. Export messages to EML or MBOX first; Outlook account settings and credentials are not imported.',
        );
      } else if (kind == UniversalImportKind.windowsMail) {
        warnings.add(
          'The Windows Mail internal store is not modified. Export messages to EML or MBOX, then select that export.',
        );
      } else {
        warnings.add('No supported mail files were found in this directory.');
      }
    }
    if (kind == UniversalImportKind.thunderbird) {
      warnings.add(
        'Mail data is read-only. Thunderbird account passwords, OAuth tokens, and settings are not imported.',
      );
    }
    if (kind == UniversalImportKind.appleMail) {
      warnings.add(
        'Apple Mail accounts and credentials are not imported. Use Mailbox → Export Mailbox or select .emlx files.',
      );
    }
    if (kind == UniversalImportKind.emClient && sources.isEmpty) {
      warnings.add(
        'eM Client database files are not imported directly. Export mail as EML or MBOX, then select the exported files.',
      );
    }
    return _ImportPlan(
      sources: sources,
      warnings: warnings,
      unsupportedFormats: unsupported.toSet().toList(),
    );
  }

  Future<_MailSource?> _sourceForFile(
    File file,
    String root,
    List<String> warnings,
  ) async {
    final extension = _extension(file.path);
    final relative = _relativePath(root, file.path);
    final folderPath = _folderNameFor(file.path, root, extension);
    if (extension == '.eml') {
      return _MailSource(
        file: file,
        folderPath: folderPath,
        type: _MailSourceType.eml,
        messageCount: 1,
      );
    }
    if (extension == '.emlx') {
      return _MailSource(
        file: file,
        folderPath: folderPath,
        type: _MailSourceType.emlx,
        messageCount: 1,
      );
    }
    if (extension == '.mbox' ||
        extension == '.mbx' ||
        (extension.isEmpty && await _hasMboxPreamble(file))) {
      return _MailSource(
        file: file,
        folderPath: folderPath,
        type: _MailSourceType.mbox,
        messageCount: await _countMboxMessages(file),
      );
    }
    if (_isUnsupportedExtension(extension) &&
        !warnings.contains(_unsupportedMessage(extension))) {
      warnings.add(_unsupportedMessage(extension));
    }
    if (relative.contains(
      '${Platform.pathSeparator}tmp${Platform.pathSeparator}',
    )) {
      return null;
    }
    return null;
  }

  Future<List<_MailSource>> _maildirSources(
    Directory root,
    String rootPath,
  ) async {
    final sources = <_MailSource>[];
    await for (final entity in root.list(recursive: true, followLinks: false)) {
      if (entity is! File) continue;
      final parentName = entity.parent.path
          .split(Platform.pathSeparator)
          .last
          .toLowerCase();
      if (parentName != 'cur' && parentName != 'new') continue;
      final folderDirectory = entity.parent.parent.path;
      final relative = _relativePath(rootPath, folderDirectory);
      final folderPath = relative.isEmpty ? 'Imported Mail' : relative;
      sources.add(
        _MailSource(
          file: entity,
          folderPath: folderPath,
          type: _MailSourceType.eml,
          messageCount: 1,
          isRead: RegExp(r':2,[^/]*S').hasMatch(entity.path),
        ),
      );
    }
    return sources;
  }

  Future<bool> _hasMboxPreamble(File file) async {
    final handle = await file.open();
    try {
      final bytes = await handle.read(5);
      return bytes.length == 5 &&
          bytes[0] == 70 &&
          bytes[1] == 114 &&
          bytes[2] == 111 &&
          bytes[3] == 109 &&
          bytes[4] == 32;
    } finally {
      await handle.close();
    }
  }

  Future<int> _countMboxMessages(File file) async {
    var separators = 0;
    await for (final line
        in file
            .openRead()
            .transform(const Utf8Decoder(allowMalformed: true))
            .transform(const LineSplitter())) {
      if (line.startsWith('From ')) separators++;
    }
    if (separators > 0) return separators;
    return await file.length() > 0 ? 1 : 0;
  }

  @override
  Future<ImportSummary> runImport({
    required String sourcePath,
    required ImportSelection selection,
    required void Function(ImportProgress progress) onProgress,
    required ImportCancellationToken cancelToken,
  }) async {
    if (kind == UniversalImportKind.imap) {
      return const ImportSummary(
        errors: [
          'IMAP sources are synchronized through the configured account page; no remote credentials are copied by this importer.',
        ],
      );
    }
    final plan = await _buildPlan(sourcePath);
    if (!selection.importFoldersAndMail) {
      return ImportSummary(
        cancelled: cancelToken.isCancelled,
        errors: selection.importSettings
            ? const [
                'This source has no compatible settings mapping to import.',
              ]
            : const [],
      );
    }
    if (plan.sources.isEmpty) {
      return ImportSummary(
        errors: plan.warnings.isEmpty
            ? const ['No supported mail files were found.']
            : plan.warnings,
      );
    }

    final native = NativeMailService.instance;
    final archiveId = await native.createLocalArchiveAccount();
    final folderIds = <String, String>{};
    var foldersImported = 0;
    var messagesImported = 0;
    var messagesSkipped = 0;
    var messagesFailed = 0;
    final errors = <String>[...plan.warnings];
    final total = plan.sources.fold<int>(
      0,
      (sum, source) => sum + source.messageCount,
    );
    var processed = 0;
    final batch = <Map<String, dynamic>>[];
    var batchBytes = 0;

    Future<void> persistBatch() async {
      if (batch.isEmpty) return;
      final result = await native.importRawMimeBatch(batch);
      messagesImported += result.inserted;
      messagesSkipped += result.skipped;
      messagesFailed += result.failed;
      errors.addAll(result.errors);
      batch.clear();
      batchBytes = 0;
    }

    for (final source in plan.sources) {
      if (cancelToken.isCancelled) break;
      final folderPath = source.folderPath.trim().isEmpty
          ? 'Imported Mail'
          : source.folderPath;
      var folderId = folderIds[folderPath];
      if (folderId == null) {
        folderId = 'import_folder_${_stableHash('${kind.name}:$folderPath')}';
        folderIds[folderPath] = folderId;
        final folderName = folderPath.split(Platform.pathSeparator).last;
        final folderType = _folderType(folderName);
        try {
          await native.importFolder({
            'id': folderId,
            'account_id': archiveId,
            'name': folderName,
            'server_path': 'Import/${kind.name}/$folderPath',
            'folder_type': folderType,
            'total_count': 0,
            'unread_count': 0,
          });
          foldersImported++;
        } catch (e) {
          errors.add('Folder "$folderName": $e');
          messagesFailed += source.messageCount;
          continue;
        }
      }

      var index = 0;
      try {
        await for (final raw in _readMessages(source)) {
          if (cancelToken.isCancelled) break;
          if (raw.isEmpty) continue;
          if (raw.length > 64 * 1024 * 1024) {
            errors.add(
              '${source.file.path}: message exceeds the 64 MB import safety limit.',
            );
            messagesFailed++;
            processed++;
            continue;
          }
          batch.add({
            'account_id': archiveId,
            'folder_id': folderId,
            'source_key': '${source.file.path}#$index',
            'raw_base64': base64Encode(raw),
            'is_read': source.isRead ?? true,
          });
          batchBytes += raw.length;
          index++;
          processed++;
          onProgress(
            ImportProgress(
              stage: 'Importing ${source.folderPath}...',
              processed: processed,
              total: total,
            ),
          );
          if (batch.length >= 8 || batchBytes >= 12 * 1024 * 1024) {
            await persistBatch();
          }
        }
      } catch (e) {
        errors.add('${source.file.path}: $e');
        messagesFailed++;
      }
    }
    await persistBatch();
    return ImportSummary(
      foldersImported: foldersImported,
      messagesImported: messagesImported,
      messagesSkipped: messagesSkipped,
      messagesFailed: messagesFailed,
      cancelled: cancelToken.isCancelled,
      errors: errors,
    );
  }

  Stream<List<int>> _readMessages(_MailSource source) async* {
    if (source.type == _MailSourceType.mbox) {
      yield* _readMbox(source.file);
      return;
    }
    if (await source.file.length() > 64 * 1024 * 1024) {
      throw StateError('Message exceeds the 64 MB import safety limit.');
    }
    final raw = await source.file.readAsBytes();
    if (source.type == _MailSourceType.emlx) {
      yield _stripEmlxEnvelope(raw);
    } else {
      yield raw;
    }
  }

  Stream<List<int>> _readMbox(File file) async* {
    final current = BytesBuilder(copy: false);
    final line = <int>[];
    await for (final chunk in file.openRead()) {
      for (final byte in chunk) {
        line.add(byte);
        if (byte != 10) continue;
        final isDelimiter =
            line.length >= 5 &&
            line[0] == 70 &&
            line[1] == 114 &&
            line[2] == 111 &&
            line[3] == 109 &&
            line[4] == 32;
        if (isDelimiter) {
          if (current.length > 0) {
            yield current.takeBytes();
          }
        } else {
          current.add(line);
        }
        line.clear();
      }
    }
    if (line.isNotEmpty) {
      final isDelimiter =
          line.length >= 5 &&
          line[0] == 70 &&
          line[1] == 114 &&
          line[2] == 111 &&
          line[3] == 109 &&
          line[4] == 32;
      if (!isDelimiter) current.add(line);
    }
    if (current.length > 0) {
      yield current.takeBytes();
    }
  }

  List<int> _stripEmlxEnvelope(List<int> raw) {
    final newline = raw.indexOf(10);
    if (newline <= 0) return raw;
    final lengthText = ascii.decode(
      raw.sublist(0, newline).where((b) => b != 13).toList(),
      allowInvalid: true,
    );
    final messageLength = int.tryParse(lengthText.trim());
    if (messageLength == null ||
        messageLength < 0 ||
        newline + 1 + messageLength > raw.length) {
      return raw;
    }
    return raw.sublist(newline + 1, newline + 1 + messageLength);
  }

  String _folderType(String name) {
    final value = name.toLowerCase();
    if (value == 'inbox') return 'inbox';
    if (value.contains('sent')) return 'sent';
    if (value.contains('draft')) return 'drafts';
    if (value.contains('trash') || value.contains('deleted')) return 'trash';
    if (value.contains('junk') || value.contains('spam')) return 'spam';
    if (value.contains('archive')) return 'archive';
    return 'custom';
  }

  String _folderNameFor(String filePath, String root, String extension) {
    final relativeDirectory = _relativePath(root, File(filePath).parent.path);
    if (extension == '.eml' || extension == '.emlx') {
      if (relativeDirectory.isEmpty || relativeDirectory == '.') {
        return 'Imported Mail';
      }
      final segments = relativeDirectory.split(Platform.pathSeparator);
      if (segments.last.toLowerCase() == 'messages') segments.removeLast();
      for (var index = 0; index < segments.length; index++) {
        if (segments[index].toLowerCase().endsWith('.mbox')) {
          segments[index] = segments[index].substring(
            0,
            segments[index].length - '.mbox'.length,
          );
        }
      }
      return segments.isEmpty
          ? 'Imported Mail'
          : segments.join(Platform.pathSeparator);
    }

    final relativeFile = _relativePath(root, filePath);
    final segments = relativeFile.split(Platform.pathSeparator);
    final leaf = segments.removeLast();
    final name = extension.isEmpty
        ? leaf
        : leaf.substring(0, leaf.length - extension.length);
    return [...segments, name].join(Platform.pathSeparator);
  }

  String _relativePath(String root, String path) {
    final normalizedRoot = root.replaceAll('/', Platform.pathSeparator);
    final normalizedPath = path.replaceAll('/', Platform.pathSeparator);
    if (normalizedPath.toLowerCase() == normalizedRoot.toLowerCase()) {
      return '';
    }
    final prefix = normalizedRoot.endsWith(Platform.pathSeparator)
        ? normalizedRoot
        : '$normalizedRoot${Platform.pathSeparator}';
    if (normalizedPath.toLowerCase().startsWith(prefix.toLowerCase())) {
      return normalizedPath.substring(prefix.length);
    }
    return normalizedPath.split(Platform.pathSeparator).last;
  }

  String _extension(String path) {
    final name = path.split(Platform.pathSeparator).last;
    final dot = name.lastIndexOf('.');
    return dot < 0 ? '' : name.substring(dot).toLowerCase();
  }

  bool _isUnsupportedExtension(String extension) =>
      const {'.pst', '.ost', '.msg'}.contains(extension.toLowerCase());

  String _unsupportedMessage(String extension) =>
      '${extension.toUpperCase()} is not read directly. Export messages to EML or MBOX and import the exported files.';

  String _stableHash(String input) {
    var low = 0x811c9dc5;
    var high = 0x9e3779b9;
    for (final byte in utf8.encode(input)) {
      low = ((low ^ byte) * 0x01000193) & 0xffffffff;
      high = ((high ^ (byte + 0x9d)) * 0x85ebca6b) & 0xffffffff;
    }
    return '${high.toRadixString(16).padLeft(8, '0')}${low.toRadixString(16).padLeft(8, '0')}';
  }
}

class _ImportPlan {
  final List<_MailSource> sources;
  final List<String> warnings;
  final List<String> unsupportedFormats;

  const _ImportPlan({
    required this.sources,
    required this.warnings,
    required this.unsupportedFormats,
  });
}

enum _MailSourceType { eml, emlx, mbox }

class _MailSource {
  final File file;
  final String folderPath;
  final _MailSourceType type;
  final int messageCount;
  final bool? isRead;

  const _MailSource({
    required this.file,
    required this.folderPath,
    required this.type,
    required this.messageCount,
    this.isRead,
  });
}
