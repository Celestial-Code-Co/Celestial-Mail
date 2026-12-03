import 'dart:async';
import 'dart:io';
import 'dart:isolate';
import 'package:sqlite3/sqlite3.dart';
import '../models/calendar_event.dart';
import '../rust/native_mail_service.dart';
import 'mail_client_importer.dart';

/// Read-only importer for eM Client SQLite `.dat` databases.
/// Never modifies or writes to the source eM Client directory.
class EmClientImporter implements MailClientImporter {
  @override
  String get id => 'em_client';

  @override
  String get clientName => 'eM Client';

  @override
  String get description =>
      'Imports accounts, folders, messages, contacts, and calendars from eM Client (read-only).';

  @override
  Future<List<String>> detectDataPaths() async {
    final candidates = <String>[];
    if (Platform.isWindows) {
      final appData = Platform.environment['APPDATA'];
      final localAppData = Platform.environment['LOCALAPPDATA'];
      if (appData != null) candidates.add('$appData\\eM Client');
      if (localAppData != null) candidates.add('$localAppData\\eM Client');
    } else if (Platform.isMacOS) {
      final home = Platform.environment['HOME'];
      if (home != null) {
        candidates.add('$home/Library/Application Support/eM Client');
      }
    } else {
      final home = Platform.environment['HOME'];
      if (home != null) {
        candidates.add('$home/.local/share/eM Client');
      }
    }

    final found = <String>[];
    for (final base in candidates) {
      final dir = Directory(base);
      if (!await dir.exists()) continue;
      if (await _looksLikeEmClientDir(dir)) {
        found.add(dir.path);
      }
      // Also check one level of profile subdirectories
      try {
        await for (final entity in dir.list(followLinks: false)) {
          if (entity is Directory && await _looksLikeEmClientDir(entity)) {
            found.add(entity.path);
          }
        }
      } catch (_) {}
    }
    return found.toSet().toList();
  }

  static Future<bool> _looksLikeEmClientDir(Directory dir) async {
    final markers = ['mail_index.dat', 'folders.dat', 'accounts.dat', 'contact_index.dat', 'event_index.dat'];
    for (final m in markers) {
      if (await File('${dir.path}${Platform.pathSeparator}$m').exists()) {
        return true;
      }
    }
    return false;
  }

  @override
  Future<ImportPreview> scanPreview(String sourcePath) async {
    return Isolate.run(() => _scanInIsolate(sourcePath));
  }

  static ImportPreview _scanInIsolate(String sourcePath) {
    final sep = Platform.pathSeparator;
    final warnings = <String>[];
    int accounts = 0;
    int folders = 0;
    int messages = 0;
    int contacts = 0;
    int events = 0;

    int countTable(String fileName, List<String> tableCandidates) {
      final file = File('$sourcePath$sep$fileName');
      if (!file.existsSync()) return 0;
      Database? db;
      try {
        db = sqlite3.open(file.path, mode: OpenMode.readOnly);
        for (final tbl in tableCandidates) {
          final exists = db.select(
            "SELECT name FROM sqlite_master WHERE type='table' AND name=?",
            [tbl],
          );
          if (exists.isNotEmpty) {
            final res = db.select('SELECT COUNT(*) AS cnt FROM "$tbl"');
            return (res.first['cnt'] as int?) ?? 0;
          }
        }
      } catch (e) {
        warnings.add('Could not read $fileName: $e');
      } finally {
        db?.dispose();
      }
      return 0;
    }

    accounts = countTable('accounts.dat', ['AccountData', 'Accounts']);
    folders = countTable('folders.dat', ['Folders']);
    messages = countTable('mail_index.dat', ['MailItems']);
    contacts = countTable('contact_index.dat', ['ContactItems']);
    events = countTable('event_index.dat', ['EventItems']);

    if (accounts == 0 && folders == 0 && messages == 0 && contacts == 0 && events == 0) {
      warnings.add('No eM Client .dat databases found in "$sourcePath".');
    }

    return ImportPreview(
      clientName: 'eM Client',
      sourcePath: sourcePath,
      accountCount: accounts,
      folderCount: folders,
      messageCount: messages,
      contactCount: contacts,
      calendarEventCount: events,
      warnings: warnings,
    );
  }

  @override
  Future<ImportSummary> runImport({
    required String sourcePath,
    required ImportSelection selection,
    required void Function(ImportProgress progress) onProgress,
    required ImportCancellationToken cancelToken,
  }) async {
    final receivePort = ReceivePort();
    final completer = Completer<Map<String, dynamic>>();

    await Isolate.spawn(
      _extractInIsolate,
      _IsolateExtractArgs(
        sendPort: receivePort.sendPort,
        sourcePath: sourcePath,
        selection: selection,
      ),
    );

    late StreamSubscription sub;
    sub = receivePort.listen((msg) {
      if (msg is Map<String, dynamic>) {
        final type = msg['type'];
        if (type == 'progress') {
          onProgress(ImportProgress(
            stage: msg['stage'] as String? ?? 'Importing…',
            processed: msg['processed'] as int? ?? 0,
            total: msg['total'] as int? ?? 0,
          ));
        } else if (type == 'done') {
          if (!completer.isCompleted) completer.complete(msg);
          sub.cancel();
          receivePort.close();
        }
      }
    });

    final extracted = await completer.future;
    if (cancelToken.isCancelled) {
      return const ImportSummary(cancelled: true);
    }

    final native = NativeMailService.instance;
    final errors = List<String>.from(extracted['errors'] as List? ?? const []);
    int accCount = 0;
    int fldCount = 0;
    int msgCount = 0;
    int contactCount = 0;
    int eventCount = 0;

    final accounts = (extracted['accounts'] as List? ?? const []).cast<Map<String, dynamic>>();
    final folders = (extracted['folders'] as List? ?? const []).cast<Map<String, dynamic>>();
    final messages = (extracted['messages'] as List? ?? const []).cast<Map<String, dynamic>>();
    final contacts = (extracted['contacts'] as List? ?? const []).cast<Map<String, dynamic>>();
    final events = (extracted['events'] as List? ?? const []).cast<Map<String, dynamic>>();

    final totalWork = accounts.length + folders.length + messages.length + contacts.length + events.length;
    int done = 0;

    if (selection.importAccounts) {
      for (final acc in accounts) {
        if (cancelToken.isCancelled) break;
        try {
          await native.addAccount(
            email: acc['email'] as String,
            displayName: acc['displayName'] as String? ?? acc['email'] as String,
            password: '',
            providerType: 'generic_imap',
            incomingProtocol: (acc['protocol'] as String? ?? 'imap'),
            authMode: 'password',
            imapHost: acc['imapHost'] as String? ?? '',
            imapPort: acc['imapPort'] as int? ?? 993,
            imapSsl: acc['imapSsl'] as bool? ?? true,
            smtpHost: acc['smtpHost'] as String? ?? '',
            smtpPort: acc['smtpPort'] as int? ?? 465,
            smtpSsl: acc['smtpSsl'] as bool? ?? true,
          );
          accCount++;
        } catch (e) {
          errors.add('Account ${acc['email']}: $e');
        }
        done++;
        onProgress(ImportProgress(stage: 'Importing accounts…', processed: done, total: totalWork));
      }
    }

    if (selection.importFoldersAndMail && !cancelToken.isCancelled) {
      for (final fld in folders) {
        if (cancelToken.isCancelled) break;
        try {
          await native.importFolder(fld);
          fldCount++;
        } catch (e) {
          errors.add('Folder ${fld['name']}: $e');
        }
        done++;
        onProgress(ImportProgress(stage: 'Importing folders…', processed: done, total: totalWork));
      }

      const batchSize = 50;
      for (int i = 0; i < messages.length; i += batchSize) {
        if (cancelToken.isCancelled) break;
        final chunk = messages.sublist(i, (i + batchSize).clamp(0, messages.length));
        try {
          msgCount += await native.importMessagesBatch(chunk);
        } catch (e) {
          errors.add('Messages batch $i: $e');
        }
        done += chunk.length;
        onProgress(ImportProgress(stage: 'Importing messages…', processed: done, total: totalWork));
      }
    }

    if (selection.importContacts && contacts.isNotEmpty && !cancelToken.isCancelled) {
      try {
        contactCount = await native.importContactsBatch(contacts);
      } catch (e) {
        errors.add('Contacts: $e');
      }
      done += contacts.length;
      onProgress(ImportProgress(stage: 'Importing contacts…', processed: done, total: totalWork));
    }

    if (selection.importCalendars && events.isNotEmpty && !cancelToken.isCancelled) {
      for (final ev in events) {
        if (cancelToken.isCancelled) break;
        try {
          await native.saveEvent(CalendarEvent(
            id: ev['id'] as String,
            calendarId: 'cal_default_local',
            title: ev['title'] as String? ?? '(No title)',
            description: ev['description'] as String? ?? '',
            location: ev['location'] as String? ?? '',
            startTime: DateTime.fromMillisecondsSinceEpoch(ev['start_time'] as int? ?? 0),
            endTime: DateTime.fromMillisecondsSinceEpoch(ev['end_time'] as int? ?? 0),
            isAllDay: ev['is_all_day'] as bool? ?? false,
          ));
          eventCount++;
        } catch (e) {
          errors.add('Event ${ev['title']}: $e');
        }
        done++;
        onProgress(ImportProgress(stage: 'Importing calendar events…', processed: done, total: totalWork));
      }
    }

    return ImportSummary(
      accountsImported: accCount,
      foldersImported: fldCount,
      messagesImported: msgCount,
      contactsImported: contactCount,
      eventsImported: eventCount,
      cancelled: cancelToken.isCancelled,
      errors: errors,
    );
  }
}

class _IsolateExtractArgs {
  final SendPort sendPort;
  final String sourcePath;
  final ImportSelection selection;

  const _IsolateExtractArgs({
    required this.sendPort,
    required this.sourcePath,
    required this.selection,
  });
}

void _extractInIsolate(_IsolateExtractArgs args) {
  final sep = Platform.pathSeparator;
  final base = args.sourcePath;
  final errors = <String>[];
  final accounts = <Map<String, dynamic>>[];
  final folders = <Map<String, dynamic>>[];
  final messages = <Map<String, dynamic>>[];
  final contacts = <Map<String, dynamic>>[];
  final events = <Map<String, dynamic>>[];

  args.sendPort.send({'type': 'progress', 'stage': 'Reading eM Client databases (read-only)…', 'processed': 0, 'total': 0});

  // 1. Folders
  if (args.selection.importFoldersAndMail) {
    final fFile = File('$base${sep}folders.dat');
    if (fFile.existsSync()) {
      Database? db;
      try {
        db = sqlite3.open(fFile.path, mode: OpenMode.readOnly);
        final rows = db.select('SELECT * FROM Folders');
        for (final r in rows) {
          final id = 'imp_em_fld_${r['id']}';
          final name = (r['name'] ?? 'Folder').toString();
          final lower = name.toLowerCase();
          String fType = 'custom';
          if (lower == 'inbox') fType = 'inbox';
          if (lower.contains('sent')) fType = 'sent';
          if (lower.contains('draft')) fType = 'drafts';
          if (lower.contains('trash') || lower.contains('deleted')) fType = 'trash';
          if (lower.contains('junk') || lower.contains('spam')) fType = 'spam';
          if (lower.contains('archive')) fType = 'archive';

          folders.add({
            'id': id,
            'account_id': 'imported_em_client',
            'name': name,
            'server_path': (r['path'] ?? name).toString(),
            'folder_type': fType,
            'unread_count': 0,
            'total_count': 0,
          });
        }
      } catch (e) {
        errors.add('folders.dat: $e');
      } finally {
        db?.dispose();
      }
    }

    // 2. Messages
    final mFile = File('$base${sep}mail_index.dat');
    if (mFile.existsSync()) {
      Database? db;
      try {
        db = sqlite3.open(mFile.path, mode: OpenMode.readOnly);
        final rows = db.select('SELECT * FROM MailItems LIMIT 10000');
        for (final r in rows) {
          final rawId = r['id'];
          final folderRaw = r['folder'] ?? r['folderId'] ?? 0;
          final subj = (r['subject'] ?? '(No subject)').toString();
          final preview = (r['preview'] ?? r['snippet'] ?? '').toString();
          final sender = (r['sender'] ?? r['fromAddress'] ?? '').toString();
          final senderName = (r['senderName'] ?? sender).toString();
          final ts = (r['date'] is int)
              ? (r['date'] as int)
              : DateTime.now().millisecondsSinceEpoch;
          messages.add({
            'id': 'imp_em_msg_$rawId',
            'account_id': 'imported_em_client',
            'folder_id': 'imp_em_fld_$folderRaw',
            'server_uid': 0,
            'server_uidl': null,
            'sender_name': senderName,
            'sender_address': sender,
            'to_recipients': <String>[],
            'cc_recipients': <String>[],
            'bcc_recipients': <String>[],
            'subject': subj,
            'snippet': preview,
            'body_text': preview,
            'body_html': null,
            'timestamp': ts,
            'is_read': (r['flags'] is int) ? ((r['flags'] as int) & 2) != 0 : true,
            'is_starred': (r['flags'] is int) ? ((r['flags'] as int) & 4) != 0 : false,
            'is_important': false,
            'is_draft': false,
            'has_attachments': false,
            'size_bytes': 0,
            'attachments': <Map<String, dynamic>>[],
            'tag_ids': <String>[],
          });
        }
      } catch (e) {
        errors.add('mail_index.dat: $e');
      } finally {
        db?.dispose();
      }
    }
  }

  // 3. Contacts
  if (args.selection.importContacts) {
    final cFile = File('$base${sep}contact_index.dat');
    if (cFile.existsSync()) {
      Database? db;
      try {
        db = sqlite3.open(cFile.path, mode: OpenMode.readOnly);
        final rows = db.select('SELECT * FROM ContactItems');
        for (final r in rows) {
          final email = (r['email'] ?? r['emailAddress'] ?? '').toString();
          final name = (r['fileAs'] ?? r['displayName'] ?? email).toString();
          if (email.isEmpty && name.isEmpty) continue;
          contacts.add({
            'id': 'imp_em_cnt_${r['id']}',
            'display_name': name,
            'email': email,
            'phone': r['phone']?.toString(),
            'company': r['companyName']?.toString(),
            'notes': null,
            'created_at': DateTime.now().millisecondsSinceEpoch,
          });
        }
      } catch (e) {
        errors.add('contact_index.dat: $e');
      } finally {
        db?.dispose();
      }
    }
  }

  // 4. Calendar Events
  if (args.selection.importCalendars) {
    final eFile = File('$base${sep}event_index.dat');
    if (eFile.existsSync()) {
      Database? db;
      try {
        db = sqlite3.open(eFile.path, mode: OpenMode.readOnly);
        final rows = db.select('SELECT * FROM EventItems');
        for (final r in rows) {
          final nowMs = DateTime.now().millisecondsSinceEpoch;
          events.add({
            'id': 'imp_em_evt_${r['id']}',
            'title': (r['summary'] ?? r['subject'] ?? '(No title)').toString(),
            'description': (r['description'] ?? '').toString(),
            'location': (r['location'] ?? '').toString(),
            'start_time': (r['start'] is int) ? r['start'] as int : nowMs,
            'end_time': (r['end'] is int) ? r['end'] as int : nowMs + 3600000,
            'is_all_day': (r['allDay'] == 1),
          });
        }
      } catch (e) {
        errors.add('event_index.dat: $e');
      } finally {
        db?.dispose();
      }
    }
  }

  args.sendPort.send({
    'type': 'done',
    'accounts': accounts,
    'folders': folders,
    'messages': messages,
    'contacts': contacts,
    'events': events,
    'errors': errors,
  });
}
