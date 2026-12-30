import 'package:celestial_mail/app.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/core/widgets/celestial_components.dart';
import 'package:celestial_mail/features/mail/execution_history_view.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/mail/message_list_view.dart';
import 'package:celestial_mail/features/mail/reading_pane_view.dart';
import 'package:celestial_mail/features/navigation/navigation_provider.dart';
import 'package:celestial_mail/features/navigation/sidebar_navigation.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import 'helpers/mock_local_notifier_channel.dart';

class _RedesignTestRepo extends MailRepository {
  final Map<String, String> settings = {'sync_interval': 'Manual only'};

  final List<EmailAccount> accounts = const [
    EmailAccount(
      id: 'acc_1',
      displayName: 'Northstar Studio',
      emailAddress: 'alex@northstar.studio',
      providerType: ProviderType.microsoft365,
      authMode: AuthMode.oauth2,
      hasCredentials: true,
      unreadCount: 2,
      totalCount: 4,
      folders: [
        EmailFolder(
          id: 'fld_inbox_1',
          accountId: 'acc_1',
          name: 'Inbox',
          type: FolderType.inbox,
          unreadCount: 2,
          totalCount: 2,
        ),
        EmailFolder(
          id: 'fld_sent_1',
          accountId: 'acc_1',
          name: 'Sent',
          type: FolderType.sent,
          totalCount: 1,
        ),
        EmailFolder(
          id: 'fld_receipts_1',
          accountId: 'acc_1',
          name: 'Receipts',
          type: FolderType.custom,
          unreadCount: 1,
          totalCount: 1,
        ),
      ],
    ),
  ];

  final List<EmailMessage> messages = [
    EmailMessage(
      id: 'm1',
      accountId: 'acc_1',
      folderId: 'fld_inbox_1',
      senderName: 'Maya Chen',
      senderAddress: 'maya@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject:
          'Q4 Design System Specification & Component Architecture Overview for Desktop Client',
      snippet: 'Updated light and dark surface tokens and spacing scales.',
      bodyText: 'Hi Alex, please review the updated spacing scales.',
      bodyHtml: '<p>Hi Alex, please review the updated spacing scales.</p>',
      timestamp: DateTime(2026, 12, 18, 9, 15),
      isRead: false,
      isStarred: true,
      category: 'primary',
      attachments: const [
        EmailAttachment(
          id: 'att_1',
          fileName: 'tokens.json',
          fileSizeBytes: 18400,
          mimeType: 'application/json',
        ),
      ],
    ),
    EmailMessage(
      id: 'm2',
      accountId: 'acc_1',
      folderId: 'fld_inbox_1',
      senderName: 'GitHub Releases',
      senderAddress: 'noreply@github.com',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Release v2.4.0 deployed cleanly',
      snippet: 'All automated checks passed on Windows x64.',
      bodyText: 'All automated checks passed on Windows x64.',
      timestamp: DateTime(2026, 12, 17, 16, 40),
      isRead: false,
      category: 'updates',
    ),
    EmailMessage(
      id: 'm3',
      accountId: 'acc_1',
      folderId: 'fld_receipts_1',
      senderName: 'Cloud Billing',
      senderAddress: 'billing@cloud.example',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'December Infrastructure Receipt',
      snippet: 'Payment confirmed.',
      bodyText: 'Payment confirmed.',
      timestamp: DateTime(2026, 12, 16, 12, 0),
      isRead: false,
      category: 'finance',
    ),
  ];

  @override
  Future<void> initialize() async {}

  @override
  Future<List<EmailAccount>> getAccounts() async => accounts;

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
  }) async => accounts.first;

  @override
  Future<void> removeAccount(String accountId) async {}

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
  }) async => accounts.first;

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      accounts.first.folders;

  @override
  Future<MailboxCounts> getMailboxCounts() async => const MailboxCounts(
    unifiedInboxTotal: 2,
    unifiedInboxUnread: 2,
    starredTotal: 1,
    starredUnread: 1,
    sentTotal: 1,
  );

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async => messages;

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
  }) async => messages;

  @override
  Future<AccountSyncResult> syncAccount(String accountId) async =>
      AccountSyncResult(
        accountId: accountId,
        state: SyncConnectionState.upToDate,
        message: 'Up to date',
        timestamp: DateTime.now(),
      );

  @override
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(
    String accountId,
  ) async => const [];

  @override
  SyncProgressSnapshot getSyncProgress() => const SyncProgressSnapshot();

  @override
  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {}

  @override
  Future<EmailMessage> fetchMessageBody(String messageId) async =>
      messages.firstWhere((m) => m.id == messageId);

  @override
  Future<void> startIdleWatchers() async {}

  @override
  List<String> pollIdleUpdates() => const [];

  @override
  Future<void> cancelSync([String? accountId]) async {}

  @override
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) async =>
      InternetSpeedProbeResult(enabled: false, measuredAt: DateTime.now());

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
    String? replyTo,
    DateTime? scheduledAt,
    String? identityName,
    String? identityEmail,
  }) async => throw UnimplementedError();

  @override
  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) async => throw UnimplementedError();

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
  Future<List<EmailTag>> getTags() async => const [
    EmailTag(id: 'tag_work', name: 'Work', color: Color(0xFF3B82F6)),
  ];

  @override
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) async => EmailTag(id: id ?? 't', name: name, color: color);

  @override
  Future<bool> toggleMessageTag(String messageId, String tagId) async => true;

  @override
  Future<Map<String, String>> getSettings() async =>
      Map<String, String>.from(settings);

  @override
  Future<void> setSetting(String key, String value) async {
    settings[key] = value;
  }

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
  }) async => const {};

  @override
  Future<List<Map<String, dynamic>>> getWorkflowExecutions({
    int limit = 50,
  }) async => const [
    {
      'id': 'exec_1',
      'workflow_name': 'Invoice Extractor',
      'status': 'completed',
      'logs': ['Matched rule', 'Extracted PDF'],
    },
  ];

  @override
  Future<List<Map<String, dynamic>>> getRuleExecutionLogs({
    int limit = 100,
  }) async => const [
    {
      'rule_name': 'GitHub Updates',
      'explanation': 'Sender domain matched github.com',
      'actions_taken': ['Set category updates'],
    },
  ];

  @override
  Future<String?> pickLocalFile() async => null;

  @override
  Future<Map<String, dynamic>> getStorageInfo() async => {
    'cst_active': true,
    'active_cst_path': r'C:\MailData\Data\celestial_mail.cst',
    'storage_dir': r'C:\MailData',
    'format_version': 2,
    'cipher': 'ChaCha20-Poly1305',
    'key_id': 'celestial_mail.cst_master_key_v1',
    'verified': true,
    'last_commit_utc': '2026-12-18T09:00:00Z',
    'last_payload_sha256': '0123456789abcdef0123456789abcdef',
    'file_size_bytes': 8192,
    'message_count': messages.length,
    'attachment_count': 1,
    'inline_cid_count': 0,
    'unique_blob_count': 1,
    'deduplicated_bytes_saved': 0,
    'legacy_sqlite_preserved': false,
    'last_error': null,
  };

  @override
  Future<Map<String, dynamic>> backupCstStore([String dest = '']) async => {
    'path': r'C:\MailData\Backups\test_backup.cst',
    'message_count': messages.length,
    'unique_blob_count': 1,
    'payload_sha256': 'fedcba9876543210',
  };

  @override
  Future<Map<String, dynamic>> createCstStore(String path) async => {
    'cst_active': true,
    'active_cst_path': path,
    'storage_dir': r'C:\MailData',
    'format_version': 2,
    'cipher': 'ChaCha20-Poly1305',
    'verified': true,
    'message_count': 0,
    'attachment_count': 0,
    'inline_cid_count': 0,
    'unique_blob_count': 0,
    'deduplicated_bytes_saved': 0,
    'legacy_sqlite_preserved': false,
  };
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  for (final resolution in const [
    Size(1280, 800),
    Size(1440, 900),
    Size(1920, 1080),
  ]) {
    for (final mode in const [ThemeMode.light, ThemeMode.dark]) {
      testWidgets(
        'Redesigned UI renders cleanly in ${mode.name} mode at ${resolution.width.toInt()}x${resolution.height.toInt()}',
        (tester) async {
          tester.view.physicalSize = resolution;
          tester.view.devicePixelRatio = 1.0;
          addTearDown(tester.view.reset);

          final repo = _RedesignTestRepo();
          repo.settings['theme_mode'] = mode.name;

          await tester.pumpWidget(
            ProviderScope(
              overrides: [mailRepositoryProvider.overrideWithValue(repo)],
              child: const CelestialMailApp(),
            ),
          );
          await tester.pumpAndSettle();

          expect(tester.takeException(), isNull);
          expect(find.byType(SidebarNavigation), findsOneWidget);
          expect(find.byType(MessageListView), findsOneWidget);
          expect(find.byType(ReadingPaneView), findsOneWidget);

          // Left Sidebar required items
          final sidebar = find.byType(SidebarNavigation);
          expect(find.descendant(of: sidebar, matching: find.text('Northstar Studio')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('alex@northstar.studio')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Inbox')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Starred')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Sent')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Drafts')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Archive')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Trash')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('RULES')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Manage Rules')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Receipts')), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('RULES & AUTOMATION')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('CUSTOM FOLDERS')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Execution History')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Local-first · Images blocked')), findsNothing);
          expect(find.text('Ctrl K'), findsNothing);
          expect(find.text('Rules & Automation'), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Contacts')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Calendar')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Tasks')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Privacy & Security')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Settings')), findsOneWidget);
          // Single profile/account entry point, single Settings entry, and no Light/Dark buttons in sidebar
          expect(find.byType(CelestialAccountSelector), findsOneWidget);
          expect(find.descendant(of: sidebar, matching: find.text('Light')), findsNothing);
          expect(find.descendant(of: sidebar, matching: find.text('Dark')), findsNothing);

          // Main Inbox & Reading View controls
          final list = find.byType(MessageListView);
          final pane = find.byType(ReadingPaneView);
          expect(find.descendant(of: list, matching: find.text('RECENT MAIL')), findsOneWidget);
          expect(find.descendant(of: list, matching: find.text('Rules & Automation')), findsNothing);
          expect(find.descendant(of: pane, matching: find.text('Back to inbox')), findsOneWidget);
          expect(find.descendant(of: pane, matching: find.text('Forward')), findsWidgets);
          expect(find.descendant(of: pane, matching: find.text('tokens.json')), findsOneWidget);
        },
      );
    }
  }

  testWidgets(
    'Supports theme switching, dedicated reading screen with Back to inbox, category filtering, and Execution History view',
    (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _RedesignTestRepo();
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const CelestialMailApp(),
        ),
      );
      await tester.pumpAndSettle();

      final container = ProviderScope.containerOf(
        tester.element(find.byType(SidebarNavigation)),
      );

      // 1. Light/Dark Theme Switching inside Settings -> Appearance
      await tester.tap(find.descendant(of: find.byType(SidebarNavigation), matching: find.text('Settings')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Appearance'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Dark'));
      await tester.pumpAndSettle();
      expect(container.read(themeSettingsProvider).themeMode, ThemeMode.dark);
      expect(repo.settings['theme_mode'], 'dark');

      await tester.tap(find.text('Light'));
      await tester.pumpAndSettle();
      expect(container.read(themeSettingsProvider).themeMode, ThemeMode.light);
      expect(repo.settings['theme_mode'], 'light');

      // Return to Inbox before testing list filtering
      await tester.tap(find.descendant(of: find.byType(SidebarNavigation), matching: find.text('Inbox')));
      await tester.pumpAndSettle();

      // 2. Category filtering
      final updatesChip = find.descendant(
        of: find.byType(CelestialCategoryChips),
        matching: find.text('Updates'),
      );
      await tester.ensureVisible(updatesChip);
      await tester.pumpAndSettle();
      await tester.tap(updatesChip);
      await tester.pumpAndSettle();
      expect(find.text('Release v2.4.0 deployed cleanly'), findsWidgets);
      expect(find.text('Maya Chen'), findsNothing);

      final allChip = find.descendant(
        of: find.byType(CelestialCategoryChips),
        matching: find.text('All'),
      );
      await tester.ensureVisible(allChip);
      await tester.pumpAndSettle();
      await tester.tap(allChip);
      await tester.pumpAndSettle();

      // 3. Dedicated Email Reading Screen via Hidden layout + Back to inbox
      container.read(mailProvider.notifier).setReadingPaneLayout('Hidden');
      await tester.pumpAndSettle();
      expect(find.byType(ReadingPaneView), findsNothing);
      // Wide table headers appear
      expect(find.text('SENDER'), findsOneWidget);
      expect(find.text('SUBJECT'), findsOneWidget);
      expect(find.text('CATEGORY'), findsOneWidget);
      expect(find.text('RECEIVED'), findsOneWidget);

      await tester.tap(find.text('Release v2.4.0 deployed cleanly'));
      await tester.pumpAndSettle();
      expect(find.byType(ReadingPaneView), findsOneWidget);
      expect(find.byType(MessageListView), findsNothing);

      await tester.tap(find.text('Back to inbox'));
      await tester.pumpAndSettle();
      expect(find.byType(MessageListView), findsOneWidget);
      expect(find.byType(ReadingPaneView), findsNothing);

      // 4. Execution History workspace view (code retained even though sidebar shortcut is hidden)
      container
          .read(navigationProvider.notifier)
          .setSection(NavSection.executionHistory);
      await tester.pumpAndSettle();
      expect(
        container.read(navigationProvider).currentSection,
        NavSection.executionHistory,
      );
      expect(find.byType(ExecutionHistoryView), findsOneWidget);
      expect(find.text('Invoice Extractor'), findsOneWidget);
      expect(find.text('GitHub Updates'), findsOneWidget);
    },
  );

  testWidgets(
    'Settings -> Storage displays active CST info and exposes working CST actions',
    (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _RedesignTestRepo();
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const CelestialMailApp(),
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(
        find.descendant(
          of: find.byType(SidebarNavigation),
          matching: find.text('Settings'),
        ),
      );
      await tester.pumpAndSettle();

      final storageTab = find.text('Storage & backup');
      final storageTabAlt = find.text('Storage');
      if (storageTab.evaluate().isNotEmpty) {
        await tester.tap(storageTab.first);
      } else {
        await tester.tap(storageTabAlt.first);
      }
      await tester.pumpAndSettle();

      expect(find.text('STORAGE & BACKUP'), findsOneWidget);
      expect(find.text('MAIL RETENTION & CLEANUP'), findsOneWidget);
      expect(find.text('Create Backup'), findsOneWidget);
      expect(find.text('Open .cst File'), findsOneWidget);
      expect(find.text('Change Storage Location'), findsOneWidget);
      expect(find.text('Open Storage Folder'), findsOneWidget);

      await tester.ensureVisible(find.text('Create Backup'));
      await tester.tap(find.text('Create Backup'));
      await tester.pumpAndSettle();
      expect(
        find.textContaining('Verified encrypted .cst backup saved'),
        findsWidgets,
      );
    },
  );
}
