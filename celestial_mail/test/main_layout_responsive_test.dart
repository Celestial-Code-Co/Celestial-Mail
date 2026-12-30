import 'package:celestial_mail/app.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/mail/message_list_view.dart';
import 'package:celestial_mail/features/mail/reading_pane_view.dart';
import 'package:celestial_mail/features/navigation/navigation_provider.dart';
import 'package:celestial_mail/features/navigation/sidebar_navigation.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import 'helpers/mock_local_notifier_channel.dart';

class _LayoutTestRepo extends MailRepository {
  final List<EmailAccount> accounts;
  final List<EmailMessage> messages;
  final Map<String, String> settings = {'sync_interval': 'Manual only'};

  _LayoutTestRepo({required this.accounts, required this.messages});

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
      accounts.where((a) => a.id == accountId).firstOrNull?.folders ?? const [];

  @override
  Future<MailboxCounts> getMailboxCounts() async {
    return MailboxCounts(
      unifiedInboxTotal: messages.length,
      unifiedInboxUnread: messages.where((m) => !m.isRead).length,
      allMailTotal: messages.length,
      allMailUnread: messages.where((m) => !m.isRead).length,
      unreadTotal: messages.where((m) => !m.isRead).length,
    );
  }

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
  }) async => messages
      .where(
        (m) =>
            quickQuery == null ||
            m.subject.toLowerCase().contains(quickQuery.toLowerCase()) ||
            m.senderName.toLowerCase().contains(quickQuery.toLowerCase()),
      )
      .toList();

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
    EmailTag(id: 'tag_design', name: 'Design', color: Color(0xFF14B8A6)),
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
  Future<void> setMessageCategory(String messageId, String category) async {}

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
  Future<Map<String, dynamic>> testRulePreview(
    Map<String, dynamic> rule,
  ) async => const {};

  @override
  Future<String?> pickLocalFile() async => null;
}

_LayoutTestRepo _createSampleRepo() {
  const account = EmailAccount(
    id: 'acc_1',
    displayName: 'Northstar Studio',
    emailAddress: 'alex@northstar.studio',
    providerType: ProviderType.microsoft365,
    authMode: AuthMode.oauth2,
    hasCredentials: true,
    unreadCount: 2,
    totalCount: 3,
    folders: [
      EmailFolder(
        id: 'fld_inbox_1',
        accountId: 'acc_1',
        name: 'Inbox',
        type: FolderType.inbox,
        unreadCount: 2,
        totalCount: 3,
      ),
      EmailFolder(
        id: 'fld_sent_1',
        accountId: 'acc_1',
        name: 'Sent',
        type: FolderType.sent,
      ),
    ],
  );

  final messages = [
    EmailMessage(
      id: 'm1',
      accountId: 'acc_1',
      folderId: 'fld_inbox_1',
      senderName: 'Maya Chen',
      senderAddress: 'maya@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Q4 Design System Tokens & Dark Mode Spec',
      snippet: 'Updated surface contrast tokens and spacing scales.',
      bodyText: 'Hi Alex, please review the updated spacing scales.',
      bodyHtml: '<p>Hi Alex, please review the updated spacing scales.</p>',
      timestamp: DateTime(2026, 12, 17, 15, 30),
      isRead: false,
      isStarred: true,
      category: 'primary',
      attachments: const [
        EmailAttachment(
          id: 'a1',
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
      senderName: 'GitHub Notifications',
      senderAddress: 'notifications@github.com',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'PR #418: Responsive three-pane layout improvements',
      snippet: 'All checks passed on Windows x64 runner.',
      bodyText: 'All checks passed on Windows x64 runner.',
      timestamp: DateTime(2026, 12, 17, 13, 15),
      isRead: false,
      category: 'updates',
    ),
    EmailMessage(
      id: 'm3',
      accountId: 'acc_1',
      folderId: 'fld_inbox_1',
      senderName: 'Jordan Lee',
      senderAddress: 'jordan@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Launch checklist confirmed for Friday',
      snippet: 'Staging verification complete.',
      bodyText: 'Staging verification complete.',
      timestamp: DateTime(2026, 12, 16, 17, 0),
      isRead: true,
      category: 'primary',
    ),
  ];

  return _LayoutTestRepo(accounts: const [account], messages: messages);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  for (final resolution in const [
    Size(1280, 800),
    Size(1440, 900),
    Size(1920, 1080),
  ]) {
    testWidgets(
      'Three-pane mail interface renders cleanly with balanced proportions at ${resolution.width.toInt()}x${resolution.height.toInt()}',
      (WidgetTester tester) async {
        tester.view.physicalSize = resolution;
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        final repo = _createSampleRepo();
        await tester.pumpWidget(
          ProviderScope(
            overrides: [mailRepositoryProvider.overrideWithValue(repo)],
            child: const CelestialMailApp(),
          ),
        );
        await tester.pumpAndSettle();

        expect(tester.takeException(), isNull);

        final sidebarSize = tester.getSize(find.byType(SidebarNavigation));
        final listSize = tester.getSize(find.byType(MessageListView));
        final paneSize = tester.getSize(find.byType(ReadingPaneView));

        expect(sidebarSize.width, inInclusiveRange(220.0, 260.0));
        expect(listSize.width, inInclusiveRange(300.0, 460.0));
        expect(paneSize.width, greaterThanOrEqualTo(520.0));
        expect(
          sidebarSize.width + listSize.width + paneSize.width,
          lessThanOrEqualTo(resolution.width + 1.0),
        );

        // Required Sidebar items (single Settings entry; duplicate Privacy & Security footer button removed)
        expect(find.text('CELESTIAL'), findsWidgets);
        expect(find.text('New message'), findsOneWidget);
        expect(find.text('Privacy & Security'), findsNothing);
        expect(find.text('Settings'), findsWidgets);
        expect(find.text('RULES & AUTOMATION'), findsNothing);
        expect(find.text('Rules & Automation'), findsNothing);
        expect(find.text('Ctrl K'), findsNothing);
      },
    );
  }

  testWidgets(
    'Three-pane interface supports collapsing sidebar, selecting/filtering messages, starring, and switching layouts',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _createSampleRepo();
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

      // 1. Collapse & re-expand sidebar
      await tester.tap(find.byTooltip('Collapse sidebar'));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(SidebarNavigation)).width, 62.0);
      expect(tester.takeException(), isNull);

      await tester.tap(find.byTooltip('Expand sidebar'));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(SidebarNavigation)).width, 236.0);

      // 2. Select another message in list
      await tester.tap(find.text('PR #418: Responsive three-pane layout improvements'));
      await tester.pumpAndSettle();
      expect(
        container.read(mailProvider).selectedMessage?.id,
        'm2',
      );
      expect(find.text('All checks passed on Windows x64 runner.'), findsWidgets);

      // 3. Filter Unread vs All
      await tester.tap(find.text('Unread').last);
      await tester.pumpAndSettle();
      expect(find.text('Jordan Lee'), findsNothing);

      await tester.tap(find.text('All').first);
      await tester.pumpAndSettle();
      expect(find.text('Jordan Lee'), findsOneWidget);

      // 4. Switch Reading Pane layout to Bottom and Hidden
      container.read(mailProvider.notifier).setReadingPaneLayout('Bottom');
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.byType(ReadingPaneView), findsOneWidget);

      container.read(mailProvider.notifier).setReadingPaneLayout('Hidden');
      await tester.pumpAndSettle();
      expect(find.byType(ReadingPaneView), findsNothing);

      container.read(mailProvider.notifier).toggleReadingPane();
      await tester.pumpAndSettle();
      expect(find.byType(ReadingPaneView), findsOneWidget);

      // 5. Navigate to Settings via sidebar footer (single entry point)
      await tester.tap(find.text('Settings').last);
      await tester.pumpAndSettle();
      expect(
        container.read(navigationProvider).currentSection,
        NavSection.settings,
      );
    },
  );
}
