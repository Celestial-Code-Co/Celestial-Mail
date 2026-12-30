import 'dart:convert';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:celestial_mail/core/models/calendar_event.dart';
import 'package:celestial_mail/core/models/contact.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/rust/native_mail_service.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';

import 'helpers/mock_local_notifier_channel.dart';

Future<(ServerSocket, int)> _startControlledImapServer(
  String rawMessage,
) async {
  final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
  server.listen((Socket socket) {
    socket.write('* OK [CAPABILITY IMAP4rev1] Controlled Dart Test IMAP\r\n');
    final buffer = StringBuffer();
    var selectedInbox = false;
    socket.listen((bytes) {
      buffer.write(utf8.decode(bytes, allowMalformed: true));
      final content = buffer.toString();
      final lines = content.split('\r\n');
      buffer.clear();
      if (!content.endsWith('\r\n')) {
        buffer.write(lines.removeLast());
      } else if (lines.isNotEmpty && lines.last.isEmpty) {
        lines.removeLast();
      }
      for (final rawLine in lines) {
        if (rawLine.trim().isEmpty) continue;
        final parts = rawLine.trim().split(RegExp(r'\s+'));
        final tag = parts.first;
        final upper = rawLine.toUpperCase();
        if (upper.contains(' LOGIN ')) {
          socket.write('$tag OK LOGIN completed\r\n');
        } else if (upper.contains(' LIST ')) {
          socket.write('* LIST (\\HasNoChildren) "/" "INBOX"\r\n');
          socket.write('* LIST (\\Sent) "/" "Sent"\r\n');
          socket.write('$tag OK LIST completed\r\n');
        } else if (upper.contains(' SELECT ')) {
          selectedInbox = upper.contains('"INBOX"') || upper.endsWith(' INBOX');
          final exists = selectedInbox ? 1 : 0;
          socket.write(
            '* $exists EXISTS\r\n* OK [UIDVALIDITY 77] Ok\r\n* OK [UIDNEXT 102] Ok\r\n',
          );
          socket.write('$tag OK [READ-WRITE] SELECT completed\r\n');
        } else if (upper.contains(' UID SEARCH ALL')) {
          if (selectedInbox) {
            socket.write('* SEARCH 101\r\n');
          } else {
            socket.write('* SEARCH\r\n');
          }
          socket.write('$tag OK SEARCH completed\r\n');
        } else if (upper.contains(' UID SEARCH ')) {
          socket.write('* SEARCH\r\n');
          socket.write('$tag OK SEARCH completed\r\n');
        } else if (upper.contains(' UID FETCH ')) {
          socket.write(
            '* 1 FETCH (UID 101 FLAGS () INTERNALDATE "28-Nov-2026 09:00:00 +0000" '
            'RFC822.SIZE ${rawMessage.length} BODY[] {${rawMessage.length}}\r\n$rawMessage)\r\n'
            '$tag OK FETCH completed\r\n',
          );
        } else if (upper.contains(' LOGOUT')) {
          socket.write('* BYE\r\n$tag OK LOGOUT completed\r\n');
          socket.close();
        } else {
          socket.write('$tag OK\r\n');
        }
      }
    });
  });
  return (server, server.port);
}

Future<(ServerSocket, int, List<String>)> _startControlledSmtpServer() async {
  final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
  final captured = <String>[];
  server.listen((Socket socket) {
    socket.write('220 localhost ESMTP Controlled Test\r\n');
    bool inData = false;
    final dataBuf = StringBuffer();
    final lineBuf = StringBuffer();

    socket.listen((bytes) {
      lineBuf.write(utf8.decode(bytes, allowMalformed: true));
      final content = lineBuf.toString();
      final lines = content.split('\r\n');
      lineBuf.clear();
      if (!content.endsWith('\r\n')) {
        lineBuf.write(lines.removeLast());
      } else if (lines.isNotEmpty && lines.last.isEmpty) {
        lines.removeLast();
      }
      for (final line in lines) {
        if (inData) {
          if (line == '.') {
            inData = false;
            captured.add(dataBuf.toString());
            dataBuf.clear();
            socket.write('250 2.0.0 Ok: queued\r\n');
          } else {
            dataBuf.writeln(line);
          }
        } else {
          final upper = line.toUpperCase();
          if (upper.startsWith('EHLO') || upper.startsWith('HELO')) {
            socket.write('250-localhost\r\n250 AUTH PLAIN LOGIN\r\n');
          } else if (upper.startsWith('AUTH PLAIN')) {
            socket.write('235 2.7.0 Authentication successful\r\n');
          } else if (upper.startsWith('MAIL FROM:') ||
              upper.startsWith('RCPT TO:')) {
            socket.write('250 2.1.0 Ok\r\n');
          } else if (upper == 'DATA') {
            inData = true;
            socket.write('354 End data with <CR><LF>.<CR><LF>\r\n');
          } else if (upper == 'QUIT') {
            socket.write('221 2.0.0 Bye\r\n');
            socket.close();
          } else {
            socket.write('250 Ok\r\n');
          }
        }
      }
    });
  });
  return (server, server.port, captured);
}

Future<(ServerSocket, int)> _startControlledPop3Server(int messageCount) async {
  final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
  final uidlBuf = StringBuffer('+OK\r\n');
  for (int i = 1; i <= messageCount; i++) {
    uidlBuf.write('$i pop-ffi-uidl-$i\r\n');
  }
  uidlBuf.write('.\r\n');
  final uidlReply = uidlBuf.toString();

  server.listen((Socket socket) {
    socket.write('+OK Controlled Dart POP3 Ready\r\n');
    final buffer = StringBuffer();
    socket.listen((bytes) {
      buffer.write(utf8.decode(bytes, allowMalformed: true));
      final content = buffer.toString();
      final lines = content.split('\r\n');
      buffer.clear();
      if (!content.endsWith('\r\n')) {
        buffer.write(lines.removeLast());
      } else if (lines.isNotEmpty && lines.last.isEmpty) {
        lines.removeLast();
      }
      for (final rawLine in lines) {
        if (rawLine.trim().isEmpty) continue;
        final upper = rawLine.trim().toUpperCase();
        if (upper.startsWith('USER ') || upper.startsWith('PASS ')) {
          socket.write('+OK\r\n');
        } else if (upper == 'CAPA') {
          socket.write('+OK Capability list follows\r\nUSER\r\nUIDL\r\n.\r\n');
        } else if (upper == 'LIST') {
          final listBuf = StringBuffer('+OK\r\n');
          for (int i = 1; i <= messageCount; i++) {
            listBuf.write('$i 160\r\n');
          }
          listBuf.write('.\r\n');
          socket.write(listBuf.toString());
        } else if (upper == 'UIDL') {
          socket.write(uidlReply);
        } else if (upper.startsWith('RETR ')) {
          final numStr = rawLine.trim().split(RegExp(r'\s+')).last;
          final msgBody =
              'From: "POP Scale $numStr" <pop$numStr@example.org>\r\n'
              'To: poptester@example.org\r\n'
              'Subject: POP3 FFI E2E Message #$numStr\r\n'
              'Date: Sat, 29 Nov 2026 10:00:00 +0000\r\n'
              '\r\n'
              'POP3 E2E body #$numStr.\r\n';
          socket.write('+OK ${msgBody.length} octets\r\n$msgBody.\r\n');
        } else if (upper == 'QUIT') {
          socket.write('+OK Bye\r\n');
          socket.close();
        } else {
          socket.write('-ERR Unknown command\r\n');
        }
      }
    });
  });
  return (server, server.port);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  test('Full FFI -> Rust -> SQLite -> Riverpod sync & SMTP send e2e', () async {
    final tempDir = await Directory.systemTemp.createTemp('celestial_ffi_e2e_');
    addTearDown(() async {
      await NativeMailService.instance.closeForTesting();
      if (await tempDir.exists()) {
        await tempDir.delete(recursive: true);
      }
    });

    const rawImapMsg =
        'From: "Real Colleague" <colleague@example.org>\r\n'
        'To: tester@example.org\r\n'
        'Subject: Live Controlled FFI Sync Test\r\n'
        'Date: Fri, 28 Nov 2026 09:15:00 +0000\r\n'
        '\r\n'
        'Body retrieved through real IMAP protocol and saved to SQLite.\r\n';

    final (imapServer, imapPort) = await _startControlledImapServer(rawImapMsg);
    final (smtpServer, smtpPort, smtpCaptured) =
        await _startControlledSmtpServer();
    addTearDown(() async {
      await imapServer.close();
      await smtpServer.close();
    });

    await NativeMailService.instance.init(customStoragePath: tempDir.path);
    final container = ProviderContainer();
    addTearDown(container.dispose);

    final notifier = container.read(mailProvider.notifier);
    await notifier.loadPersistedData();

    // 1. Verify empty initial state
    expect(container.read(mailProvider).accounts, isEmpty);
    expect(container.read(mailProvider).messages, isEmpty);

    final savedContact = await NativeMailService.instance.saveContact(
      ContactRecord(
        id: 'contact_ffi_roundtrip',
        displayName: 'Avery Example',
        email: 'avery@example.org',
        phone: '+1 555 0100',
        company: 'Example Works',
        notes: 'Imported and editable',
        createdAt: 1_795_600_000_000,
      ),
    );
    expect(savedContact.displayName, 'Avery Example');
    expect(
      (await NativeMailService.instance.getContacts()).single.email,
      'avery@example.org',
    );

    await NativeMailService.instance.saveContact(
      ContactRecord(
        id: savedContact.id,
        displayName: 'Avery Example',
        email: 'avery.updated@example.org',
        phone: savedContact.phone,
        company: savedContact.company,
        notes: savedContact.notes,
        createdAt: savedContact.createdAt,
      ),
    );
    expect(
      (await NativeMailService.instance.getContacts()).single.email,
      'avery.updated@example.org',
    );
    await NativeMailService.instance.deleteContact(savedContact.id);
    expect(await NativeMailService.instance.getContacts(), isEmpty);

    expect(
      await NativeMailService.instance.importContactsBatch([
        {
          'id': 'contact_ffi_imported',
          'display_name': 'Imported Contact',
          'email': 'imported@example.org',
          'phone': null,
          'company': 'Imported Co.',
          'notes': null,
          'created_at': 1_795_600_000_001,
        },
      ]),
      1,
    );
    expect(
      (await NativeMailService.instance.getContacts()).single.displayName,
      'Imported Contact',
    );
    await NativeMailService.instance.deleteContact('contact_ffi_imported');

    // 2. Add real account pointed at controlled local IMAP/SMTP servers
    final acc = await notifier.addAccount(
      displayName: 'E2E Test User',
      emailAddress: 'tester@example.org',
      providerType: ProviderType.genericImap,
      authMode: AuthMode.appPassword,
      password: 'test-app-password',
      incomingProtocol: 'imap',
      imapHost: '127.0.0.1',
      imapPort: imapPort,
      imapSsl: false,
      smtpHost: '127.0.0.1',
      smtpPort: smtpPort,
      smtpSsl: false,
    );

    addTearDown(() async {
      await NativeMailService.instance.removeAccount(acc.id);
    });

    // Wait for initial triggered sync to complete
    for (int i = 0; i < 40; i++) {
      await Future.delayed(const Duration(milliseconds: 100));
      if (!container.read(mailProvider).isSyncing) break;
    }

    // 3. Verify real synced message and DB counts
    var state = container.read(mailProvider);
    expect(state.accounts.length, 1);
    expect(
      state.messages.length,
      1,
      reason:
          'syncState=${state.syncConnectionState}, syncStatus=${state.syncStatus}, errors=${state.syncErrors}',
    );
    expect(state.messages.first.subject, 'Live Controlled FFI Sync Test');
    expect(state.mailboxCounts.unifiedInboxTotal, 1);
    expect(state.mailboxCounts.unifiedInboxUnread, 1);
    expect(state.syncConnectionState, SyncConnectionState.upToDate);

    final syncDiagnostics = await NativeMailService.instance.getSyncDiagnostics(
      acc.id,
    );
    expect(
      syncDiagnostics.any(
        (record) =>
            record.accountId == acc.id && record.messagesDiscovered >= 1,
      ),
      isTrue,
    );

    // 4. Refresh again and verify NO duplicates are created
    await notifier.triggerSendReceive();
    state = container.read(mailProvider);
    expect(state.messages.length, 1);
    expect(state.mailboxCounts.unifiedInboxTotal, 1);

    // 5. Send real email over SMTP and verify Sent folder + DB count
    await notifier.sendEmail(
      fromAccountId: acc.id,
      to: const ['recipient@example.org'],
      subject: 'E2E Outbound SMTP Test',
      bodyText: 'Sent over controlled SMTP.',
    );

    state = container.read(mailProvider);
    expect(smtpCaptured.length, 1);
    expect(smtpCaptured.first, contains('E2E Outbound SMTP Test'));
    expect(state.mailboxCounts.sentTotal, 1);
    expect(
      state.messages.any((m) => m.subject == 'E2E Outbound SMTP Test'),
      isTrue,
    );

    // 6. Verify OAuth2 auth_mode + settings persist cleanly in SQLite
    await NativeMailService.instance.setSetting(
      'oauth.client_id.microsoft365',
      'test-microsoft-client-id',
    );
    final savedSettings = await NativeMailService.instance.getSettings();
    expect(
      savedSettings['oauth.client_id.microsoft365'],
      'test-microsoft-client-id',
    );

    await NativeMailService.instance.updateAccount(
      id: acc.id,
      authMode: 'oauth2',
    );
    final reloadedAccounts = await NativeMailService.instance.getAccounts();
    final updatedAcc = reloadedAccounts.firstWhere((a) => a.id == acc.id);
    expect(updatedAcc.authMode, AuthMode.oauth2);

    // Native encrypted .cst migration, validation, and restore verification.
    final cstMigration = await NativeMailService.instance.migrateToCst();
    expect(cstMigration['verified'], true);
    expect((cstMigration['messages_migrated'] as num?)?.toInt(), 2);
    final cstPath = cstMigration['cst_path']! as String;
    final cstValidation = await NativeMailService.instance.validateCstStore(
      cstPath,
    );
    expect(cstValidation['valid'], true);
    expect(cstValidation['message_count'], 2);
    final cstRestore = await NativeMailService.instance.restoreCstStore(
      cstPath,
    );
    expect(cstRestore['message_count'], 2);

    // 7. Verify Calendar & Task CRUD persistence + FFI error propagation
    final now = DateTime.now();
    await NativeMailService.instance.saveEvent(
      CalendarEvent(
        id: 'evt_e2e_1',
        calendarId: 'cal_default_personal',
        title: 'FFI E2E Calendar Event',
        startTime: now,
        endTime: now.add(const Duration(hours: 1)),
        color: const Color(0xFF38BDF8),
      ),
    );
    final events = await NativeMailService.instance.getEvents(
      now.subtract(const Duration(days: 1)),
      now.add(const Duration(days: 1)),
    );
    expect(
      events.any(
        (e) => e.id == 'evt_e2e_1' && e.title == 'FFI E2E Calendar Event',
      ),
      isTrue,
    );
    await NativeMailService.instance.deleteEvent('evt_e2e_1');
    final afterDeleteEvents = await NativeMailService.instance.getEvents(
      now.subtract(const Duration(days: 1)),
      now.add(const Duration(days: 1)),
    );
    expect(afterDeleteEvents.any((e) => e.id == 'evt_e2e_1'), isFalse);

    // Invalid calendar FK must throw (no silent FFI error swallowing)
    await expectLater(
      NativeMailService.instance.saveEvent(
        CalendarEvent(
          id: 'evt_bad_fk',
          calendarId: 'nonexistent_calendar_id',
          title: 'Should Fail FK',
          startTime: now,
          endTime: now.add(const Duration(hours: 1)),
          color: const Color(0xFF38BDF8),
        ),
      ),
      throwsException,
    );

    final savedTask = await NativeMailService.instance.saveTask({
      'id': 'tsk_e2e_1',
      'list_name': 'General',
      'title': 'FFI E2E Task',
      'notes': 'Persisted in SQLite',
      'priority': 'High',
      'reminder': 'None',
      'is_completed': false,
      'subtasks_json': '[]',
    });
    expect(savedTask['title'], 'FFI E2E Task');
    final tasks = await NativeMailService.instance.getTasks();
    expect(tasks.any((t) => t['id'] == 'tsk_e2e_1'), isTrue);
    await NativeMailService.instance.deleteTask('tsk_e2e_1');
    final afterDeleteTasks = await NativeMailService.instance.getTasks();
    expect(afterDeleteTasks.any((t) => t['id'] == 'tsk_e2e_1'), isFalse);

    // 8. Verify >100 POP3 messages (150) download in ONE Send & Receive over FFI with zero duplicates
    final (popServer, popPort) = await _startControlledPop3Server(150);
    addTearDown(() async => popServer.close());

    final popAcc = await notifier.addAccount(
      displayName: 'POP3 E2E User',
      emailAddress: 'poptester@example.org',
      providerType: ProviderType.genericPop3,
      authMode: AuthMode.plainPassword,
      password: 'pop-secret-password',
      incomingProtocol: 'pop3',
      imapHost: '127.0.0.1',
      imapPort: popPort,
      imapSsl: false,
      smtpHost: '127.0.0.1',
      smtpPort: smtpPort,
      smtpSsl: false,
    );
    addTearDown(() async {
      await NativeMailService.instance.removeAccount(popAcc.id);
    });

    for (int i = 0; i < 60; i++) {
      await Future.delayed(const Duration(milliseconds: 100));
      if (!container.read(mailProvider).isSyncing) break;
    }

    state = container.read(mailProvider);
    final popMessages = state.messages
        .where((m) => m.accountId == popAcc.id)
        .toList();
    expect(popMessages.length, 150);
    expect(state.syncProgress.messagesDiscovered, 150);
    expect(state.syncProgress.messagesDownloaded, 150);
    expect(state.syncProgress.messagesRemaining, 0);
    expect(state.syncProgress.totalBytesDownloaded, greaterThan(0));

    // Re-sync POP3 account -> 0 duplicates
    await notifier.triggerSendReceive(accountId: popAcc.id);
    state = container.read(mailProvider);
    expect(state.messages.where((m) => m.accountId == popAcc.id).length, 150);

    // 9. Verify controlled HTTP speed probe over FFI
    final speedServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => speedServer.close(force: true));
    final payload = List<int>.filled(256 * 1024, 0x5A);
    speedServer.listen((HttpRequest req) async {
      req.response.statusCode = HttpStatus.ok;
      req.response.headers.contentLength = payload.length;
      req.response.add(payload);
      await req.response.close();
    });

    final probe = await NativeMailService.instance.measureNetworkSpeed(
      downloadUrl: 'http://127.0.0.1:${speedServer.port}/probe.bin',
    );
    expect(probe.enabled, isTrue);
    expect(probe.error, isNull);
    expect(probe.bytesDownloaded, payload.length);
    expect(probe.downloadMbps, greaterThan(0));

    // 10. Verify download speed limit FFI & SQLite persistence
    await NativeMailService.instance.setDownloadSpeedLimit(524288);
    final persistedSettings = await NativeMailService.instance.getSettings();
    expect(persistedSettings['download_speed_limit'], '524288');
    final snap = NativeMailService.instance.getSyncProgress();
    expect(snap.downloadSpeedLimitBytesPerSec, 524288);
    await NativeMailService.instance.setDownloadSpeedLimit(0);

    // 11. Verify full settings persistence & restart restoration across ProviderContainer
    await NativeMailService.instance.setSetting('theme_mode', 'light');
    await NativeMailService.instance.setSetting('wallpaper', 'ocean');
    await NativeMailService.instance.setSetting('notify_new_mail', 'false');
    await NativeMailService.instance.setSetting('notify_sound', 'true');
    await NativeMailService.instance.setSetting(
      'download_speed_limit',
      '1048576',
    );
    await NativeMailService.instance.setSetting(
      'sync_interval',
      'Every 10 minutes',
    );
    await NativeMailService.instance.setSetting(
      'attachment_directory',
      r'C:\CustomAttachments',
    );
    await NativeMailService.instance.setSetting('block_remote_images', 'false');
    await NativeMailService.instance.setSetting('block_tracking', 'false');

    // Simulate app restart with a brand-new ProviderContainer
    final restartedContainer = ProviderContainer();
    addTearDown(restartedContainer.dispose);
    await restartedContainer
        .read(themeSettingsProvider.notifier)
        .loadPersistedSettings();
    await restartedContainer.read(mailProvider.notifier).initializeOnStartup();

    final restoredTheme = restartedContainer.read(themeSettingsProvider);
    expect(restoredTheme.themeMode, ThemeMode.light);
    expect(restoredTheme.wallpaper.name, 'ocean');
    expect(restoredTheme.persistenceError, isNull);

    final restoredMail = restartedContainer.read(mailProvider);
    expect(restoredMail.syncIntervalSetting, 'Every 10 minutes');
    expect(restoredMail.blockRemoteImages, isFalse);
    expect(restoredMail.blockTracking, isFalse);

    final reloadedMap = await NativeMailService.instance.getSettings();
    expect(reloadedMap['notify_new_mail'], 'false');
    expect(reloadedMap['notify_sound'], 'true');
    expect(reloadedMap['download_speed_limit'], '1048576');
    expect(reloadedMap['attachment_directory'], r'C:\CustomAttachments');

    // 12. Verify independent incoming + outgoing detailed connection testing via FFI
    final detailedOk = await NativeMailService.instance.testConnectionDetailed(
      email: 'cs.gandhidham@divyashipping.com',
      password: 'secret-password',
      incomingProtocol: 'imap',
      authMode: 'password',
      imapHost: '127.0.0.1',
      imapPort: imapPort,
      imapSsl: false,
      smtpHost: '127.0.0.1',
      smtpPort: smtpPort,
      smtpSsl: false,
    );
    expect(detailedOk.overallOk, isTrue);
    expect(detailedOk.incoming.ok, isTrue);
    expect(detailedOk.outgoing.ok, isTrue);

    final detailedDnsErr = await NativeMailService.instance.testConnectionDetailed(
      email: 'cs.gandhidham@divyashipping.com',
      password: 'secret-password',
      incomingProtocol: 'imap',
      authMode: 'password',
      imapHost: '127.0.0.1',
      imapPort: imapPort,
      imapSsl: false,
      smtpHost: 'nonexistent.invalid',
      smtpPort: 465,
      smtpSsl: true,
    );
    expect(detailedDnsErr.overallOk, isFalse);
    expect(detailedDnsErr.incoming.ok, isTrue);
    expect(detailedDnsErr.outgoing.ok, isFalse);
    expect(detailedDnsErr.outgoing.errorKind, 'dns_failure');

    // 13. Verify operational encrypted .cst storage lifecycle via FFI (1 IMAP + 1 Sent + 150 POP3 = 152)
    final storageInfo = await NativeMailService.instance.getStorageInfo();
    expect(storageInfo['cst_active'], isTrue);
    expect(storageInfo['verified'], isTrue);
    expect((storageInfo['message_count'] as num?)?.toInt(), 152);
    expect(
      File(
        '${tempDir.path}${Platform.pathSeparator}Data${Platform.pathSeparator}celestial_mail.db',
      ).existsSync(),
      isFalse,
    );

    final cstBackup = await NativeMailService.instance.backupCstStore();
    final cstBackupPath = cstBackup['path']! as String;
    expect(File(cstBackupPath).existsSync(), isTrue);

    final secondCstPath =
        '${tempDir.path}${Platform.pathSeparator}Data${Platform.pathSeparator}second_vault.cst';
    final createdInfo = await NativeMailService.instance.createCstStore(
      secondCstPath,
    );
    expect(createdInfo['cst_active'], isTrue);
    expect((createdInfo['message_count'] as num?)?.toInt(), 0);
    expect(File(secondCstPath).existsSync(), isTrue);

    final reopenedInfo = await NativeMailService.instance.openCstStore(
      cstBackupPath,
    );
    expect((reopenedInfo['message_count'] as num?)?.toInt(), 152);

    final corruptCstPath =
        '${tempDir.path}${Platform.pathSeparator}Data${Platform.pathSeparator}corrupt.cst';
    final rawBytes = File(cstBackupPath).readAsBytesSync();
    rawBytes[rawBytes.length - 1] ^= 0xFF;
    File(corruptCstPath).writeAsBytesSync(rawBytes);
    await expectLater(
      NativeMailService.instance.openCstStore(corruptCstPath),
      throwsA(anything),
    );
  });
}
