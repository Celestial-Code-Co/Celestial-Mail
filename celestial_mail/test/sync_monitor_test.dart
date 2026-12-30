import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/app.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/core/widgets/custom_title_bar.dart';
import 'package:celestial_mail/core/rules/mail_rule.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/settings/settings_view.dart';
import 'package:celestial_mail/features/mail/sync_monitor_panel.dart';

import 'helpers/mock_local_notifier_channel.dart';

class _SyncMonitorFakeRepo extends MailRepository {
  final List<EmailAccount> accounts;
  List<SyncDiagnosticRecord> diagnostics = const [];
  SyncProgressSnapshot currentProgress = const SyncProgressSnapshot();
  Completer<AccountSyncResult>? activeSyncCompleter;
  int mailRulesLoadCount = 0;
  bool cancelCalled = false;
  final List<String> removedAccountIds = [];

  _SyncMonitorFakeRepo({required this.accounts});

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
  Future<void> removeAccount(String accountId) async {
    removedAccountIds.add(accountId);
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
  }) async => accounts.first;

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      accounts.first.folders;

  @override
  Future<MailboxCounts> getMailboxCounts() async => const MailboxCounts();

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async => const [];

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
  }) async => const [];

  @override
  Future<AccountSyncResult> syncAccount(String accountId) {
    final c = Completer<AccountSyncResult>();
    activeSyncCompleter = c;
    return c.future;
  }

  @override
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(
    String accountId,
  ) async =>
      diagnostics.where((record) => record.accountId == accountId).toList();

  @override
  SyncProgressSnapshot getSyncProgress() => currentProgress;

  @override
  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {}

  @override
  Future<EmailMessage> fetchMessageBody(String messageId) =>
      throw UnimplementedError();

  @override
  Future<void> startIdleWatchers() async {}

  @override
  List<String> pollIdleUpdates() => const [];

  @override
  Future<void> cancelSync([String? accountId]) async {
    cancelCalled = true;
    currentProgress = SyncProgressSnapshot(
      isSyncing: true,
      accountId: currentProgress.accountId,
      accountName: currentProgress.accountName,
      protocol: currentProgress.protocol,
      phase: SyncPhase.downloadingMessages,
      connectionStatus: 'Cancelling…',
      messagesDiscovered: currentProgress.messagesDiscovered,
      messagesDownloaded: currentProgress.messagesDownloaded,
      messagesRemaining: currentProgress.messagesRemaining,
      totalBytesDownloaded: currentProgress.totalBytesDownloaded,
      currentBytesPerSec: 0,
      averageBytesPerSec: currentProgress.averageBytesPerSec,
      elapsedMs: currentProgress.elapsedMs,
      cancellationRequested: true,
    );
  }

  @override
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) async {
    return InternetSpeedProbeResult(
      enabled: true,
      endpoint: downloadUrl,
      downloadMbps: 48.5,
      uploadMbps: uploadUrl != null ? 14.2 : null,
      latencyMs: 18,
      bytesDownloaded: 1048576,
      bytesUploaded: uploadUrl != null ? 262144 : 0,
      measuredAt: DateTime.now(),
    );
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
  Future<List<EmailTag>> getTags() async => const [];

  @override
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) async => EmailTag(id: id ?? 't', name: name, color: color);

  @override
  Future<bool> toggleMessageTag(String messageId, String tagId) async => true;

  @override
  Future<Map<String, String>> getSettings() async => const {
    'sync_interval': 'Manual only',
  };

  @override
  Future<void> setSetting(String key, String value) async {}

  @override
  Future<List<Map<String, dynamic>>> getMailRules() async {
    mailRulesLoadCount++;
    return const [];
  }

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
  Future<String?> pickLocalFile() async => null;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  testWidgets(
    'Global search surface follows system brightness and shows focus clearly',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 120);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);
      tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
      addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);

      final repo = _SyncMonitorFakeRepo(accounts: const []);

      Widget searchBar() => ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: MaterialApp(
          themeMode: ThemeMode.system,
          theme: ThemeData.light().copyWith(
            inputDecorationTheme: const InputDecorationTheme(
              filled: true,
              fillColor: Colors.black,
            ),
          ),
          darkTheme: ThemeData.dark().copyWith(
            inputDecorationTheme: const InputDecorationTheme(
              filled: true,
              fillColor: Colors.black,
            ),
          ),
          home: const Scaffold(
            body: SizedBox(height: 60, child: ActionHeaderBar()),
          ),
        ),
      );

      await tester.pumpWidget(searchBar());
      await tester.pumpAndSettle();

      final textField = tester.widget<TextField>(find.byType(TextField).first);
      expect(textField.decoration?.filled, isFalse);
      expect(textField.decoration?.fillColor, Colors.transparent);

      var surface = tester.widget<AnimatedContainer>(
        find.byKey(const ValueKey('global-mail-search-surface')),
      );
      var decoration = surface.decoration! as BoxDecoration;
      expect(decoration.color, CelestialThemePalette.dark.search);
      expect(decoration.color, isNot(Colors.black));

      await tester.tap(find.byType(TextField).first);
      await tester.pumpAndSettle();
      surface = tester.widget<AnimatedContainer>(
        find.byKey(const ValueKey('global-mail-search-surface')),
      );
      decoration = surface.decoration! as BoxDecoration;
      expect(
        (decoration.border! as Border).top.color,
        CelestialColors.darkAccent,
      );

      tester.platformDispatcher.platformBrightnessTestValue = Brightness.light;
      await tester.pumpAndSettle();
      surface = tester.widget<AnimatedContainer>(
        find.byKey(const ValueKey('global-mail-search-surface')),
      );
      decoration = surface.decoration! as BoxDecoration;
      expect(decoration.color, CelestialThemePalette.light.search);
      expect(
        (decoration.border! as Border).top.color,
        CelestialColors.lightAccent,
      );
    },
  );

  test(
    'RulesNotifier loads rules through the injected mail repository',
    () async {
      final repo = _SyncMonitorFakeRepo(accounts: const []);
      final container = ProviderContainer(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
      );
      addTearDown(container.dispose);

      container.read(rulesProvider);
      await Future<void>.delayed(Duration.zero);

      expect(repo.mailRulesLoadCount, 1);
    },
  );

  test(
    'SyncProgressSnapshot formatting units and zero handling are accurate',
    () {
      expect(SyncProgressSnapshot.formatThroughput(0), '0 KB/s');
      expect(SyncProgressSnapshot.formatThroughput(-1), '0 KB/s');
      expect(SyncProgressSnapshot.formatThroughput(512 * 1024), '512 KB/s');
      expect(
        SyncProgressSnapshot.formatThroughput(1.8 * 1024 * 1024),
        '1.8 MB/s',
      );

      expect(SyncProgressSnapshot.formatBytes(0), '0 B');
      expect(SyncProgressSnapshot.formatBytes(44669337), '42.6 MB');

      expect(SyncProgressSnapshot.formatDurationClock(24000), '00:24');
      expect(SyncProgressSnapshot.formatDurationClock(35000), '00:35');

      expect(SyncProgressSnapshot.formatMbps(null), 'Not measurable');
      expect(SyncProgressSnapshot.formatMbps(14.4), '14.4 Mbps');
    },
  );

  testWidgets(
    'Compact status bar expands into live sync & speed monitor and handles cancel',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);

      final repo = _SyncMonitorFakeRepo(
        accounts: const [
          EmailAccount(
            id: 'acc_pop_1',
            displayName: 'POP3 Inbox',
            emailAddress: 'user@example.org',
            providerType: ProviderType.genericPop3,
            authMode: AuthMode.plainPassword,
            incomingProtocol: 'pop3',
            hasCredentials: true,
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
      await tester.pumpAndSettle();

      // Collapsed by default so normal inbox is uncluttered
      expect(find.text('Sync & Network'), findsOneWidget);
      expect(find.text('EMAIL SYNCHRONIZATION PROGRESS'), findsNothing);

      // Start sync and stream live telemetry
      repo.currentProgress = const SyncProgressSnapshot(
        isSyncing: true,
        accountId: 'acc_pop_1',
        accountName: 'POP3 Inbox',
        protocol: 'pop3',
        phase: SyncPhase.downloadingMessages,
        connectionStatus: 'Connected to 127.0.0.1:995 (POP3)',
        messagesDiscovered: 850,
        messagesDownloaded: 245,
        messagesRemaining: 605,
        totalBytesDownloaded: 44669337,
        currentBytesPerSec: 1.8 * 1024 * 1024,
        averageBytesPerSec: 1.5 * 1024 * 1024,
        mailDownloadMbps: 15.1,
        elapsedMs: 24000,
        estimatedRemainingMs: 35000,
        mailLatencyMs: 22,
      );

      unawaited(container.read(mailProvider.notifier).triggerSendReceive());
      await tester.pump(const Duration(milliseconds: 550));

      // Compact status bar shows live stats
      expect(find.text('245/850'), findsOneWidget);
      expect(find.text('1.8 MB/s'), findsOneWidget);
      expect(find.text('ETA 00:35'), findsOneWidget);
      expect(find.text('22 ms'), findsOneWidget);

      // Expand detailed dashboard
      await tester.tap(find.text('Sync & Network'));
      await tester.pump();

      expect(find.text('EMAIL SYNCHRONIZATION PROGRESS'), findsOneWidget);
      expect(find.text('NETWORK & SPEED MONITOR'), findsOneWidget);
      expect(find.text('245 / 850'), findsOneWidget);
      expect(find.text('605'), findsOneWidget);
      expect(find.text('42.6 MB'), findsOneWidget);
      expect(find.text('00:24'), findsOneWidget);
      expect(find.text('00:35'), findsOneWidget);
      // Disabled controlled speed test must show 'Disabled' (never fake Mbps!)
      expect(find.text('Disabled'), findsNWidgets(2));

      // Cancel via UI button
      await tester.tap(find.text('Cancel Sync'));
      await tester.pump();
      expect(repo.cancelCalled, isTrue);

      // Finish sync as cancelled so no pending timers remain
      repo.currentProgress = const SyncProgressSnapshot(
        isSyncing: false,
        accountId: 'acc_pop_1',
        accountName: 'POP3 Inbox',
        protocol: 'pop3',
        phase: SyncPhase.cancelled,
        connectionStatus: 'Cancelled (245 of 850 message(s) saved)',
        messagesDiscovered: 850,
        messagesDownloaded: 245,
        messagesRemaining: 605,
        totalBytesDownloaded: 44669337,
        currentBytesPerSec: 0,
        averageBytesPerSec: 1.5 * 1024 * 1024,
        elapsedMs: 24000,
      );
      repo.activeSyncCompleter!.complete(
        const AccountSyncResult(
          accountId: 'acc_pop_1',
          state: SyncConnectionState.cancelled,
          message: 'Synchronization cancelled · 245 saved',
          messagesRetrieved: 245,
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Synchronization cancelled'), findsWidgets);
      expect(find.text('0 KB/s'), findsWidgets);
    },
  );

  testWidgets('View Sync Details loads persisted account diagnostics', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1400, 900);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo =
        _SyncMonitorFakeRepo(
            accounts: const [
              EmailAccount(
                id: 'acc_diag',
                displayName: 'Diagnostic Mail',
                emailAddress: 'diag@example.org',
                providerType: ProviderType.genericImap,
                authMode: AuthMode.plainPassword,
                hasCredentials: true,
              ),
            ],
          )
          ..diagnostics = [
            SyncDiagnosticRecord(
              id: 1,
              accountId: 'acc_diag',
              accountName: 'Diagnostic Mail',
              accountEmail: 'diag@example.org',
              startedAt: DateTime(2026, 1, 2, 10),
              completedAt: DateTime(2026, 1, 2, 10, 0, 5),
              status: 'auth_required',
              messagesDiscovered: 0,
              messagesDownloaded: 0,
              messagesSkipped: 0,
              messagesFailed: 0,
              failedOperation: 'authentication',
              errors: const ['IMAP login rejected: invalid credentials'],
            ),
          ];

    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(home: Scaffold(body: SyncStatusBarArea())),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('View Sync Details'));
    await tester.pumpAndSettle();

    expect(find.text('Synchronization diagnostics'), findsOneWidget);
    expect(find.text('Diagnostic Mail · diag@example.org'), findsOneWidget);
    expect(find.text('Failed operation: authentication'), findsOneWidget);
    expect(
      find.text('IMAP login rejected: invalid credentials'),
      findsOneWidget,
    );
    expect(find.text('Copy Diagnostic Details'), findsOneWidget);
  });

  testWidgets(
    'SettingsView groups receiving and speed controls on the Network page',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1400, 1100);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _SyncMonitorFakeRepo(accounts: const []);
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(home: Scaffold(body: SettingsView())),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Network'));
      await tester.pumpAndSettle();

      expect(find.text('RECEIVING'), findsOneWidget);
      expect(
        find.text('Enable automatic mail synchronization'),
        findsOneWidget,
      );
      expect(find.text('Synchronization interval'), findsOneWidget);
      expect(find.text('Maximum messages per synchronization'), findsOneWidget);
      expect(find.text('Keep a copy on the server'), findsOneWidget);
      expect(
        find.text('Delete from server after successful download'),
        findsOneWidget,
      );

      expect(find.text('INTERNET SPEED & PERFORMANCE'), findsOneWidget);
      expect(find.text('Download speed limit'), findsOneWidget);
      expect(
        find.text('LIVE SPEED MONITORING (ACTUAL MEASUREMENTS)'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'Privacy settings and policy describe storage without claiming database encryption',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1400, 1100);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _SyncMonitorFakeRepo(accounts: const []);
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(home: Scaffold(body: SettingsView())),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Privacy & security'));
      await tester.pumpAndSettle();

      expect(find.text('Local database storage'), findsOneWidget);
      expect(
        find.textContaining('encrypted .cst (Celestial Storage Technology) containers'),
        findsOneWidget,
      );
      expect(find.text('Local-first SQLite encryption'), findsNothing);

      await tester.tap(find.text('View Privacy Policy'));
      await tester.pumpAndSettle();
      expect(find.text('DRAFT — OWNER REVIEW REQUIRED'), findsNothing);
      expect(find.text('Publication details'), findsNothing);
      expect(find.textContaining('To be supplied'), findsNothing);
      expect(find.text('Privacy Policy'), findsOneWidget);
      expect(find.text('1. Local-first data storage'), findsOneWidget);
      expect(find.text('2. Credential handling and Windows DPAPI'), findsOneWidget);
      expect(find.text('3. Analytics and telemetry'), findsOneWidget);
      expect(
        find.textContaining(
          'does not encrypt the live SQLite working database itself',
        ),
        findsOneWidget,
      );

      await tester.tap(find.byTooltip('Back'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('About'));
      await tester.pumpAndSettle();
      expect(find.textContaining('not configured in this build'), findsNothing);
      await tester.ensureVisible(find.text('Terms & Conditions'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Terms & Conditions'));
      await tester.pumpAndSettle();
      expect(find.text('DRAFT — OWNER REVIEW REQUIRED'), findsNothing);
      expect(find.text('Publication details'), findsNothing);
      expect(find.textContaining('To be set by the publisher'), findsNothing);
      expect(find.text('Terms & Conditions'), findsOneWidget);
      expect(find.text('1. Acceptance of terms'), findsOneWidget);
      expect(find.text('12. Warranty disclaimer'), findsOneWidget);
      expect(find.text('13. Limitation of liability'), findsOneWidget);

      await tester.tap(find.byTooltip('Back'));
      await tester.pumpAndSettle();
      expect(find.text('Terms & Conditions'), findsOneWidget);
    },
  );

  testWidgets(
    'Storage & backup keeps encrypted .cst storage only and removes .cma',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1400, 1100);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _SyncMonitorFakeRepo(accounts: const []);
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(home: Scaffold(body: SettingsView())),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Storage & backup'));
      await tester.pumpAndSettle();

      expect(find.text('STORAGE & BACKUP'), findsOneWidget);
      expect(find.text('MAIL RETENTION & CLEANUP'), findsOneWidget);
      expect(find.text('Create Backup'), findsOneWidget);
      expect(find.text('Open .cst File'), findsOneWidget);
      expect(find.text('Change Storage Location'), findsOneWidget);
      expect(find.text('Open Storage Folder'), findsOneWidget);
      expect(find.text('Native CELESTIAL Mail Archive (.cma)'), findsNothing);
      expect(find.text('Export .cma Archive'), findsNothing);
      expect(find.text('Validate .cma Archive'), findsNothing);
      expect(find.text('Import .cma Archive'), findsNothing);
      expect(
        find.text('CELESTIAL STORAGE (.CST) & INTEGRITY DIAGNOSTICS'),
        findsNothing,
      );
    },
  );

  testWidgets(
    'Settings exposes Gmail-style Filters & Rules panel',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1400, 1100);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _SyncMonitorFakeRepo(accounts: const []);
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(home: Scaffold(body: SettingsView())),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Filters & Rules'));
      await tester.pumpAndSettle();

      expect(find.text('FILTERS & AUTOMATIC RULES'), findsOneWidget);
      expect(find.text('Create a new filter'), findsOneWidget);
      await tester.tap(find.text('Create a new filter'));
      await tester.pumpAndSettle();

      expect(
        find.text('Create Filter · Step 1 of 2 (Match Criteria)'),
        findsOneWidget,
      );
      expect(find.text('Test filter'), findsOneWidget);
      expect(find.text('Continue to actions →'), findsOneWidget);
    },
  );

  testWidgets(
    'Accounts page reconnects and syncs per account, and confirms local data removal',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1400, 1100);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final repo = _SyncMonitorFakeRepo(
        accounts: const [
          EmailAccount(
            id: 'acc_failed',
            displayName: 'Failed Mail',
            emailAddress: 'failed@example.org',
            providerType: ProviderType.genericImap,
            authMode: AuthMode.oauth2,
            hasCredentials: true,
            syncState: SyncConnectionState.authenticationRequired,
            lastError: 'Authentication failed. Re-authorize the account.',
          ),
        ],
      );
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(home: Scaffold(body: SettingsView())),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Accounts'));
      await tester.pumpAndSettle();

      expect(find.text('Reconnect Account'), findsOneWidget);
      expect(find.text('Sync Now'), findsOneWidget);
      expect(find.text('View Details'), findsOneWidget);

      await tester.tap(find.text('Sync Now'));
      await tester.pump();
      expect(repo.activeSyncCompleter, isNotNull);
      repo.activeSyncCompleter!.complete(
        const AccountSyncResult(
          accountId: 'acc_failed',
          state: SyncConnectionState.authenticationRequired,
          message: 'Authentication required',
          errors: ['Authentication required'],
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.text('Remove Account'));
      await tester.pumpAndSettle();
      expect(
        find.textContaining('will delete its locally stored messages'),
        findsOneWidget,
      );
      expect(find.text('Cancel'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(repo.removedAccountIds, isEmpty);

      await tester.tap(find.text('Remove Account'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Remove Account and Local Mail'));
      await tester.pumpAndSettle();
      expect(repo.removedAccountIds, ['acc_failed']);
    },
  );

  test('ThemeSettingsNotifier surfaces persistence errors instead of swallowing them', () async {
    final repo = _FailingSettingsRepo();
    final container = ProviderContainer(
      overrides: [mailRepositoryProvider.overrideWithValue(repo)],
    );
    addTearDown(container.dispose);

    await expectLater(
      container
          .read(themeSettingsProvider.notifier)
          .setThemeMode(ThemeMode.light),
      throwsException,
    );
    expect(
      container.read(themeSettingsProvider).persistenceError,
      contains('SQLite write failed'),
    );
  });
}

class _FailingSettingsRepo extends _SyncMonitorFakeRepo {
  _FailingSettingsRepo() : super(accounts: const []);

  @override
  Future<void> setSetting(String key, String value) async {
    throw Exception('SQLite write failed');
  }
}
