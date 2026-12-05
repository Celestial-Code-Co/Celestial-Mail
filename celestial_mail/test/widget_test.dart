import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:celestial_mail/app.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/rust/native_mail_service.dart';
import 'package:celestial_mail/features/accounts/add_account_dialog.dart';
import 'package:celestial_mail/features/calendar/calendar_provider.dart';
import 'package:celestial_mail/features/calendar/calendar_view.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/settings/settings_view.dart';

import 'helpers/mock_local_notifier_channel.dart';

class _InMemoryTestMailRepository implements MailRepository {
  final List<EmailAccount> accounts;
  final List<EmailMessage> messages;

  _InMemoryTestMailRepository({
    List<EmailAccount>? accounts,
    List<EmailMessage>? messages,
  }) : accounts = accounts ?? [],
       messages = messages ?? [];

  @override
  Future<void> initialize() async {}

  @override
  Future<List<EmailAccount>> getAccounts() async => List.unmodifiable(accounts);

  @override
  Future<EmailAccount> addAccount({
    required String email,
    required String displayName,
    required String password,
    required ProviderType providerType,
    required String incomingProtocol,
    String authMode = 'password',
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  }) async {
    final acc = EmailAccount(
      id: 'acc_test_${accounts.length + 1}',
      displayName: displayName,
      emailAddress: email,
      providerType: providerType,
      authMode: authMode == 'oauth2' ? AuthMode.oauth2 : AuthMode.appPassword,
      incomingProtocol: incomingProtocol,
      imapHost: imapHost ?? '',
      imapPort: imapPort ?? 993,
      imapSsl: imapSsl ?? true,
      smtpHost: smtpHost ?? '',
      smtpPort: smtpPort ?? 465,
      smtpSsl: smtpSsl ?? true,
      hasCredentials: password.isNotEmpty,
      folders: [
        EmailFolder(
          id: 'fld_test_inbox',
          name: 'Inbox',
          type: FolderType.inbox,
          accountId: 'acc_test_${accounts.length + 1}',
        ),
        EmailFolder(
          id: 'fld_test_sent',
          name: 'Sent',
          type: FolderType.sent,
          accountId: 'acc_test_${accounts.length + 1}',
        ),
      ],
    );
    accounts.add(acc);
    return acc;
  }

  @override
  Future<void> removeAccount(String accountId) async {
    accounts.removeWhere((a) => a.id == accountId);
    messages.removeWhere((m) => m.accountId == accountId);
  }

  @override
  Future<EmailAccount> updateAccount({
    required String id,
    String? displayName,
    String? password,
    String? providerType,
    String? incomingProtocol,
    String? authMode,
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
    bool? isActive,
  }) async {
    return accounts.firstWhere((a) => a.id == id);
  }

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async {
    return accounts.where((a) => a.id == accountId).firstOrNull?.folders ??
        const [];
  }

  @override
  Future<MailboxCounts> getMailboxCounts() async {
    final inbox = messages.where((m) => m.folderId.contains('inbox')).toList();
    final sent = messages.where((m) => m.folderId.contains('sent')).toList();
    return MailboxCounts(
      unifiedInboxTotal: inbox.length,
      unifiedInboxUnread: inbox.where((m) => !m.isRead).length,
      allMailTotal: messages.length,
      allMailUnread: messages.where((m) => !m.isRead).length,
      unreadTotal: messages.where((m) => !m.isRead).length,
      sentTotal: sent.length,
    );
  }

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async {
    return List.unmodifiable(messages);
  }

  @override
  Future<List<EmailMessage>> searchMessages({
    String? sender,
    String? recipient,
    String? subject,
    String? body,
    String? accountId,
    String? tagId,
    bool? hasAttachments,
    bool? isRead,
    DateTime? dateFrom,
    DateTime? dateTo,
    String? quickQuery,
    bool useIndex = false,
  }) async {
    return messages.where((m) {
      if (subject != null &&
          subject.isNotEmpty &&
          !m.subject.toLowerCase().contains(subject.toLowerCase())) {
        return false;
      }
      return true;
    }).toList();
  }

  @override
  Future<AccountSyncResult> syncAccount(String accountId) async {
    return AccountSyncResult(
      accountId: accountId,
      state: SyncConnectionState.upToDate,
      message: 'Up to date',
      timestamp: DateTime.now(),
    );
  }

  @override
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(
    String accountId,
  ) async => const [];

  @override
  SyncProgressSnapshot getSyncProgress() => const SyncProgressSnapshot();

  @override
  Future<EmailMessage> fetchMessageBody(String messageId) =>
      throw UnimplementedError();

  @override
  Future<void> startIdleWatchers() async {}

  @override
  List<String> pollIdleUpdates() => const [];

  @override
  Future<void> cancelSync([String? accountId]) async {}

  @override
  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {}

  @override
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) async {
    return const InternetSpeedProbeResult(enabled: false);
  }

  @override
  Future<EmailMessage> sendEmail({
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
    String? bodyHtml,
    List<EmailAttachment> attachments = const [],
  }) async {
    final msg = EmailMessage(
      id: 'msg_sent_${messages.length + 1}',
      accountId: accountId,
      folderId: 'fld_${accountId}_sent',
      senderName: 'Test Sender',
      senderAddress: 'sender@example.org',
      toRecipients: to,
      subject: subject,
      snippet: bodyText,
      bodyText: bodyText,
      timestamp: DateTime.now(),
      isRead: true,
    );
    messages.add(msg);
    return msg;
  }

  @override
  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) async {
    final msg = EmailMessage(
      id: id ?? 'msg_draft_1',
      accountId: accountId,
      folderId: 'fld_${accountId}_drafts',
      senderName: 'Test Sender',
      senderAddress: 'sender@example.org',
      toRecipients: to,
      subject: subject,
      snippet: bodyText,
      bodyText: bodyText,
      timestamp: DateTime.now(),
      isRead: true,
      isDraft: true,
    );
    messages.add(msg);
    return msg;
  }

  @override
  Future<void> markRead(String messageId, bool isRead) async {}

  @override
  Future<void> setStarred(String messageId, bool isStarred) async {}

  @override
  Future<void> setImportant(String messageId, bool isImportant) async {}

  @override
  Future<String> moveMessage(String messageId, String targetFolderId) async =>
      targetFolderId;

  @override
  Future<void> deleteMessage(String messageId) async {}

  @override
  Future<List<EmailTag>> getTags() async => const [];

  @override
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) async {
    return EmailTag(id: id ?? 'tag_1', name: name, color: color);
  }

  @override
  Future<bool> toggleMessageTag(String messageId, String tagId) async => true;

  @override
  Future<Map<String, String>> getSettings() async => const {
    'sync_interval': 'Manual only',
  };

  @override
  Future<void> setSetting(String key, String value) async {}

  @override
  Future<List<Map<String, dynamic>>> getMailRules() async => const [];

  @override
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) async {}

  @override
  Future<void> deleteMailRule(String ruleId) async {}

  @override
  Future<void> reorderMailRules(List<String> orderedIds) async {}

  @override
  Future<Map<String, dynamic>> applyMailRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) async => const {'evaluated': 0, 'matched': 0, 'actions_applied': 0};

  @override
  Future<String?> getOAuthClientSecret(String key) async => null;

  @override
  Future<String?> pickLocalFile() async => null;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  testWidgets(
    'CELESTIAL Mail starts with zero demo data when no accounts exist',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);

      final repo = _InMemoryTestMailRepository();

      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const CelestialMailApp(),
        ),
      );
      await tester.pumpAndSettle();

      // Verify Add Account dialog opens automatically when 0 accounts exist
      expect(find.text('Connect Email Account'), findsOneWidget);

      // Close dialog to inspect empty workspace
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();

      // Ensure NO fictional demo strings exist anywhere
      expect(find.textContaining('Northstar'), findsNothing);
      expect(find.textContaining('Maya Chen'), findsNothing);
      expect(find.textContaining('Jordan Lee'), findsNothing);
      expect(find.text('Figma'), findsNothing);
      expect(find.text('GitHub'), findsNothing);
      expect(find.text('Notion'), findsNothing);
      expect(find.textContaining('All accounts up to date'), findsNothing);

      // Verify honest empty and status state
      expect(find.text('No Connected Accounts'), findsOneWidget);
      expect(
        find.text('Not connected · No accounts configured'),
        findsOneWidget,
      );
      expect(find.text('0 messages · 0 unread'), findsOneWidget);
    },
  );

  testWidgets(
    'CELESTIAL Mail displays real repository accounts and database counts',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);

      final repo = _InMemoryTestMailRepository(
        accounts: [
          const EmailAccount(
            id: 'acc_real_1',
            displayName: 'Test Workspace',
            emailAddress: 'tester@example.org',
            providerType: ProviderType.genericImap,
            authMode: AuthMode.appPassword,
            hasCredentials: true,
            folders: [
              EmailFolder(
                id: 'fld_acc_real_1_inbox',
                name: 'Inbox',
                type: FolderType.inbox,
                accountId: 'acc_real_1',
                totalCount: 1,
                unreadCount: 1,
              ),
            ],
          ),
        ],
        messages: [
          EmailMessage(
            id: 'msg_real_1',
            accountId: 'acc_real_1',
            folderId: 'fld_acc_real_1_inbox',
            senderName: 'Real Contact',
            senderAddress: 'contact@example.org',
            toRecipients: const ['tester@example.org'],
            subject: 'Real SQLite Message',
            snippet: 'Stored in SQLite',
            bodyText: 'Hello from SQLite database.',
            timestamp: DateTime(2026, 11, 28, 9, 0),
            isRead: false,
          ),
        ],
      );

      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const CelestialMailApp(),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Test Workspace'), findsOneWidget);
      expect(find.text('Real Contact'), findsOneWidget);
      expect(find.text('Real SQLite Message'), findsWidgets);
      expect(find.text('1 messages · 1 unread'), findsOneWidget);

      // Never falsely displays "Up to date" before sync completed
      expect(find.text('Not connected'), findsOneWidget);
    },
  );

  testWidgets(
    'Add account dialog uses IMAP/POP without Gmail tile, keeps Auto-detect, and avoids Gmail auto-switch',
    (tester) async {
      tester.view.physicalSize = const Size(1280, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      final emptyRepo = _InMemoryTestMailRepository();
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(emptyRepo)],
          child: const MaterialApp(home: Scaffold(body: AddAccountDialog())),
        ),
      );
      await tester.pump();

      // No separate Gmail tile or Gmail-specific UI
      expect(find.text('Gmail'), findsNothing);
      expect(find.text('Google / Gmail'), findsNothing);
      expect(find.text('Google OAuth 2.0 (Browser)'), findsNothing);
      expect(find.text('Connect Google'), findsNothing);
      expect(find.text('GMAIL APP PASSWORD'), findsNothing);
      expect(find.text('App Passwords'), findsNothing);
      expect(find.text('IMAP (993)'), findsNothing);
      expect(find.text('POP3 (995)'), findsNothing);

      // Expected 5 providers with renamed IMAP & POP options
      expect(find.text('Outlook / Microsoft 365'), findsOneWidget);
      expect(find.text('Apple iCloud'), findsOneWidget);
      expect(find.text('Yahoo Mail'), findsOneWidget);
      expect(find.text('IMAP'), findsOneWidget);
      expect(find.text('POP'), findsOneWidget);
      expect(
        find.text('SSL/TLS · Incoming and outgoing mail'),
        findsNWidgets(2),
      );
      expect(find.text('PASSWORD / APP PASSWORD'), findsOneWidget);

      // Entering a Gmail address must not auto-switch provider
      await tester.enterText(
        find.widgetWithText(TextField, 'name@example.com'),
        'user@gmail.com',
      );
      await tester.pump();
      expect(find.text('PASSWORD / APP PASSWORD'), findsOneWidget);

      // Expand Advanced Server Settings and run Auto-detect for IMAP
      await tester.ensureVisible(
        find.text('Show advanced server configuration'),
      );
      await tester.tap(find.text('Show advanced server configuration'));
      await tester.pump();
      expect(find.text('Auto-detect server settings'), findsOneWidget);

      await tester.ensureVisible(find.text('Auto-detect server settings'));
      await tester.tap(find.text('Auto-detect server settings'));
      await tester.pumpAndSettle();
      expect(find.text('imap.gmail.com'), findsOneWidget);
      expect(find.text('993'), findsAtLeastNWidgets(1));
      expect(find.text('smtp.gmail.com'), findsOneWidget);
      expect(find.text('465'), findsAtLeastNWidgets(1));

      // Switch to POP manually and verify Auto-detect populates pop.gmail.com:995
      await tester.ensureVisible(find.text('POP'));
      await tester.tap(find.text('POP'));
      await tester.pump();
      await tester.ensureVisible(find.text('Auto-detect server settings'));
      await tester.tap(find.text('Auto-detect server settings'));
      await tester.pumpAndSettle();
      expect(find.text('pop.gmail.com'), findsOneWidget);
      expect(find.text('995'), findsAtLeastNWidgets(1));
    },
  );

  testWidgets('Accounts settings do not expose Google OAuth credentials', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1440, 1000);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          mailRepositoryProvider.overrideWithValue(
            _InMemoryTestMailRepository(),
          ),
        ],
        child: const MaterialApp(home: Scaffold(body: SettingsView())),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Accounts'));
    await tester.pumpAndSettle();

    expect(find.text('GOOGLE OAUTH CREDENTIALS'), findsNothing);
    expect(find.text('Google OAuth Client ID'), findsNothing);
    expect(find.text('Google OAuth Client Secret'), findsNothing);
    expect(find.text('Google / Gmail'), findsNothing);
    expect(find.text('Microsoft OAuth Client ID'), findsNothing);
    expect(find.text('Yahoo OAuth Client ID'), findsNothing);
  });

  testWidgets('Legacy Google accounts cannot reconnect or synchronize', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1440, 1000);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          mailRepositoryProvider.overrideWithValue(
            _InMemoryTestMailRepository(
              accounts: const [
                EmailAccount(
                  id: 'legacy_google',
                  displayName: 'Legacy Google',
                  emailAddress: 'user@gmail.com',
                  providerType: ProviderType.gmail,
                  authMode: AuthMode.oauth2,
                  hasCredentials: true,
                ),
              ],
            ),
          ),
        ],
        child: const MaterialApp(home: Scaffold(body: SettingsView())),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Accounts'));
    await tester.pumpAndSettle();

    expect(find.text('Google integration disabled'), findsOneWidget);
    expect(find.text('Google integration paused'), findsOneWidget);
    expect(find.text('Reconnect Account'), findsNothing);
    expect(find.text('Update Password'), findsNothing);
    final syncButton = tester.widget<TextButton>(
      find.ancestor(
        of: find.text('Google integration disabled'),
        matching: find.byType(TextButton),
      ),
    );
    expect(syncButton.onPressed, isNull);
  });

  testWidgets('Manual Gmail App Password account can sync and update password', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1440, 1000);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          mailRepositoryProvider.overrideWithValue(
            _InMemoryTestMailRepository(
              accounts: const [
                EmailAccount(
                  id: 'manual_gmail',
                  displayName: 'Personal Gmail',
                  emailAddress: 'user@gmail.com',
                  providerType: ProviderType.gmail,
                  authMode: AuthMode.appPassword,
                  incomingProtocol: 'imap',
                  imapHost: 'imap.gmail.com',
                  imapPort: 993,
                  imapSsl: true,
                  smtpHost: 'smtp.gmail.com',
                  smtpPort: 465,
                  smtpSsl: true,
                  hasCredentials: true,
                ),
              ],
            ),
          ),
        ],
        child: const MaterialApp(home: Scaffold(body: SettingsView())),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Accounts'));
    await tester.pumpAndSettle();

    expect(find.text('Google integration disabled'), findsNothing);
    expect(find.text('Sync Now'), findsOneWidget);
    expect(find.text('Update Password'), findsOneWidget);
  });

  testWidgets(
    'Selecting folder or tag exits Advanced Search and Compose traps cleanly',
    (tester) async {
      tester.view.physicalSize = const Size(1280, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      final repo = _InMemoryTestMailRepository(
        accounts: [
          EmailAccount(
            id: 'acc_test_1',
            displayName: 'Nav User',
            emailAddress: 'nav@example.com',
            providerType: ProviderType.genericImap,
            authMode: AuthMode.plainPassword,
            hasCredentials: true,
            folders: [
              EmailFolder(
                id: 'fld_test_inbox',
                name: 'Inbox',
                type: FolderType.inbox,
                accountId: 'acc_test_1',
              ),
              EmailFolder(
                id: 'fld_test_sent',
                name: 'Sent',
                type: FolderType.sent,
                accountId: 'acc_test_1',
              ),
            ],
          ),
        ],
      );

      late ProviderContainer container;
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: Consumer(
            builder: (context, ref, _) {
              container = ProviderScope.containerOf(context);
              return const CelestialMailApp();
            },
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      container.read(mailProvider.notifier).openAdvancedSearch();
      await tester.pump();
      expect(find.text('Find exactly what matters.'), findsOneWidget);

      container.read(mailProvider.notifier).selectFolder('fld_test_inbox');
      await tester.pump();
      expect(find.text('Find exactly what matters.'), findsNothing);
      expect(container.read(mailProvider).isAdvancedSearchOpen, isFalse);

      container.read(mailProvider.notifier).openCompose();
      await tester.pump();
      expect(container.read(mailProvider).isComposeOpen, isTrue);

      container.read(mailProvider.notifier).selectFolder('fld_test_sent');
      await tester.pump();
      expect(container.read(mailProvider).isComposeOpen, isFalse);

      container.read(mailProvider.notifier).openCompose();
      await tester.pump();
      container.read(mailProvider.notifier).selectTag('tag_test');
      await tester.pump();
      expect(container.read(mailProvider).isComposeOpen, isFalse);
    },
  );

  testWidgets(
    'CalendarView renders full 6-week grid including November 30, 2026',
    (tester) async {
      tester.view.physicalSize = const Size(1280, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      final tempDir = Directory.systemTemp.createTempSync(
        'celestial_cal_widget_',
      );
      addTearDown(() {
        if (tempDir.existsSync()) {
          tempDir.deleteSync(recursive: true);
        }
      });
      await NativeMailService.instance.init(customStoragePath: tempDir.path);

      late ProviderContainer container;
      await tester.pumpWidget(
        ProviderScope(
          child: Consumer(
            builder: (context, ref, _) {
              container = ProviderScope.containerOf(context);
              return const MaterialApp(home: Scaffold(body: CalendarView()));
            },
          ),
        ),
      );
      await tester.pump();

      container
          .read(calendarProvider.notifier)
          .selectDate(DateTime(2026, 11, 1));
      await tester.pump();

      expect(find.text('November 2026'), findsOneWidget);
      // November 1, 2026 is Sunday -> spans 6 weeks; Nov 30 must be rendered!
      expect(find.text('30'), findsWidgets);
    },
  );
}
