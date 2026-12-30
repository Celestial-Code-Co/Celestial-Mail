import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/rules/mail_rule.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/core/widgets/receiving_account_badge.dart';
import 'package:celestial_mail/core/widgets/wallpaper_scrim.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/mail/rules_dialog.dart';
import 'package:celestial_mail/features/navigation/navigation_provider.dart';
import 'package:celestial_mail/features/navigation/sidebar_navigation.dart';
import 'package:celestial_mail/features/settings/settings_view.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import 'helpers/mock_local_notifier_channel.dart';

class _RulesFakeRepo extends MailRepository {
  final List<Map<String, dynamic>> storedRules = [];
  final Map<String, String> settings = {'sync_interval': 'Manual only'};
  final List<(String, String)> categoryOverrides = [];
  bool rejectInvalidRule = false;
  List<String> lastReordered = [];

  @override
  Future<void> initialize() async {}
  @override
  Future<List<EmailAccount>> getAccounts() async => [
    const EmailAccount(
      id: 'acc_1',
      displayName: 'Alex',
      emailAddress: 'alex@example.com',
      providerType: ProviderType.genericImap,
      authMode: AuthMode.plainPassword,
      incomingProtocol: 'imap',
      folders: [
        EmailFolder(
          id: 'fld_inbox',
          accountId: 'acc_1',
          name: 'Inbox',
          type: FolderType.inbox,
        ),
        EmailFolder(
          id: 'fld_receipts',
          accountId: 'acc_1',
          name: 'Receipts',
          type: FolderType.custom,
        ),
      ],
    ),
  ];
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
  }) async => (await getAccounts()).first;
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
  }) async => (await getAccounts()).first;
  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      (await getAccounts()).first.folders;
  @override
  Future<MailboxCounts> getMailboxCounts() async => const MailboxCounts();
  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async => [
    EmailMessage(
      id: 'm1',
      accountId: 'acc_1',
      folderId: 'fld_inbox',
      senderName: 'Billing',
      senderAddress: 'billing@vendor.io',
      toRecipients: const ['alex@example.com'],
      subject: 'Invoice #10',
      snippet: 'Attached invoice',
      bodyText: 'Invoice body',
      timestamp: DateTime(2026, 12, 17, 10),
    ),
  ];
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
      (await getMessages('inbox')).first;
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
  }) async => InternetSpeedProbeResult(enabled: false, measuredAt: DateTime.now());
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
    EmailTag(id: 'tag_vip', name: 'VIP', color: Colors.amber),
    EmailTag(id: 'tag_temp', name: 'Temp', color: Colors.blue),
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
  Future<Map<String, String>> getSettings() async => Map<String, String>.from(settings);
  @override
  Future<void> setSetting(String key, String value) async {
    settings[key] = value;
  }
  @override
  Future<void> setMessageCategory(String messageId, String category) async {
    categoryOverrides.add((messageId, category));
  }
  @override
  Future<List<Map<String, dynamic>>> getMailRules() async =>
      List<Map<String, dynamic>>.from(storedRules);
  @override
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) async {
    if (rejectInvalidRule && (ruleJson['name'] as String? ?? '').trim().isEmpty) {
      throw Exception('Rule name cannot be empty.');
    }
    final idx = storedRules.indexWhere((r) => r['id'] == ruleJson['id']);
    if (idx >= 0) {
      storedRules[idx] = ruleJson;
    } else {
      storedRules.add(ruleJson);
    }
  }
  @override
  Future<void> deleteMailRule(String ruleId) async {
    storedRules.removeWhere((r) => r['id'] == ruleId);
  }
  @override
  Future<void> reorderMailRules(List<String> orderedIds) async {
    lastReordered = orderedIds;
  }
  @override
  Future<Map<String, dynamic>> applyMailRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) async => const {'evaluated': 1, 'matched': 1, 'actions_applied': 2};
  @override
  Future<Map<String, dynamic>> testRulePreview(Map<String, dynamic> rule) async => {
    'evaluated': 1,
    'matched_count': 1,
    'matches': [
      {
        'message_id': 'm1',
        'subject': 'Invoice #10',
        'sender': 'billing@vendor.io',
        'matched': true,
        'traces': [
          {'reason': 'Matched sender_domain (equals) vendor.io'},
        ],
      },
    ],
  };
  @override
  Future<String?> pickLocalFile() async => null;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();
  test('ThemeSettings provides distinct Light and Dark defaults', () {
    final dark = ThemeSettings.defaultsFor(ThemeMode.dark);
    final light = ThemeSettings.defaultsFor(ThemeMode.light);

    expect(dark.themeMode, ThemeMode.dark);
    expect(light.themeMode, ThemeMode.light);
    expect(dark.overlayDarkness, greaterThan(light.overlayDarkness));
    expect(dark.vignetteIntensity, greaterThan(light.vignetteIntensity));
    expect(dark.hasActiveWallpaper, isTrue);

    final none = dark.copyWith(wallpaper: CelestialWallpaper.none);
    expect(none.hasActiveWallpaper, isFalse);
    expect(
      none.panelColor(
        CelestialThemePalette.dark,
        CelestialColors.darkSurface,
        showWallpaperInArea: true,
      ),
      CelestialColors.darkSurface,
    );
  });

  testWidgets('WallpaperCanvas renders presets and vignette without error', (
    tester,
  ) async {
    final settings = ThemeSettings.defaultsFor(ThemeMode.dark).copyWith(
      wallpaper: CelestialWallpaper.nebula,
      blurIntensity: 8.0,
      wallpaperOpacity: 0.8,
      vignetteIntensity: 0.6,
      overlayDarkness: 0.4,
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 300,
            height: 200,
            child: WallpaperCanvas(
              settings: settings,
              isDark: true,
              basePageColor: CelestialColors.darkPage,
            ),
          ),
        ),
      ),
    );
    expect(find.byType(WallpaperCanvas), findsOneWidget);
  });

  testWidgets(
    'ReceivingAccountBadge renders name, email, and connection type',
    (tester) async {
      const account = EmailAccount(
        id: 'acc_1',
        displayName: 'Abhinav',
        emailAddress: 'nx@example.org',
        providerType: ProviderType.genericPop3,
        authMode: AuthMode.plainPassword,
        incomingProtocol: 'pop3',
      );
      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(
            body: ReceivingAccountBadge(account: account, showPrefix: true),
          ),
        ),
      );
      expect(find.text('Received by: '), findsOneWidget);
      expect(find.text('Abhinav | nx@example.org | POP3'), findsOneWidget);

      await tester.tap(find.text('Abhinav | nx@example.org | POP3'));
      await tester.pumpAndSettle();
      expect(find.text('Incoming Server'), findsNothing);
      expect(find.text('Close'), findsOneWidget);
    },
  );

  test('MailRule serializes and deserializes multi-condition AND/OR rules', () {
    const rule = MailRule(
      id: 'r1',
      name: 'Invoices',
      enabled: true,
      priority: 1,
      matchAll: false,
      conditions: [
        RuleCondition(
          field: RuleConditionField.senderDomain,
          operator: RuleConditionOperator.equals,
          value: 'stripe.com',
        ),
        RuleCondition(field: RuleConditionField.hasAttachment, value: 'true'),
      ],
      actions: [
        RuleAction(type: RuleActionType.star),
        RuleAction(type: RuleActionType.moveToFolder, value: 'fld_invoices'),
      ],
      stopProcessing: true,
    );
    final roundTrip = MailRule.fromJson(rule.toJson());
    expect(roundTrip.id, 'r1');
    expect(roundTrip.matchAll, isFalse);
    expect(roundTrip.conditions.length, 2);
    expect(roundTrip.actions.length, 2);
    expect(roundTrip.stopProcessing, isTrue);
  });

  test('MailRule serializes folder condition, remove_tag action, and AND/OR/NOT groups', () {
    const rule = MailRule(
      id: 'r_groups',
      name: 'Grouped Filter',
      enabled: true,
      priority: 2,
      matchAll: true,
      matchMode: 'all',
      conditions: [
        RuleCondition(
          field: RuleConditionField.folder,
          operator: RuleConditionOperator.equals,
          value: 'fld_inbox',
        ),
      ],
      conditionGroups: [
        RuleConditionGroup(
          matchMode: 'any',
          conditions: [
            RuleCondition(
              field: RuleConditionField.attachmentType,
              operator: RuleConditionOperator.equals,
              value: 'pdf',
            ),
            RuleCondition(
              field: RuleConditionField.subjectContains,
              operator: RuleConditionOperator.contains,
              value: 'receipt',
            ),
          ],
        ),
        RuleConditionGroup(
          matchMode: 'none',
          conditions: [
            RuleCondition(
              field: RuleConditionField.spamStatus,
              operator: RuleConditionOperator.equals,
              value: 'spam',
            ),
          ],
        ),
      ],
      actions: [
        RuleAction(type: RuleActionType.removeTag, value: 'tag_temp'),
        RuleAction(type: RuleActionType.setCategory, value: 'finance_audit'),
      ],
    );

    final json = rule.toJson();
    expect(json['match_mode'], 'all');
    expect((json['condition_groups'] as List).length, 2);

    final roundTrip = MailRule.fromJson(json);
    expect(roundTrip.conditions.first.field, RuleConditionField.folder);
    expect(roundTrip.conditionGroups.length, 2);
    expect(roundTrip.conditionGroups[0].matchMode, 'any');
    expect(roundTrip.conditionGroups[1].matchMode, 'none');
    expect(roundTrip.actions.first.type, RuleActionType.removeTag);
    expect(roundTrip.actions[1].value, 'finance_audit');
  });

  test('RulesNotifier duplicates rules with reindexed priority and MailNotifier tracks custom category overrides', () async {
    final repo = _RulesFakeRepo();
    final container = ProviderContainer(
      overrides: [mailRepositoryProvider.overrideWithValue(repo)],
    );
    addTearDown(container.dispose);

    final rulesNotifier = container.read(rulesProvider.notifier);
    const r1 = MailRule(
      id: 'rule_1',
      name: 'First',
      conditions: [RuleCondition(field: RuleConditionField.senderDomain, value: 'vendor.io')],
      actions: [RuleAction(type: RuleActionType.star)],
    );
    await rulesNotifier.saveRule(r1);
    final dup = await rulesNotifier.duplicateRule(container.read(rulesProvider).first);
    expect(dup.name, 'First (Copy)');
    final list = container.read(rulesProvider);
    expect(list.length, 2);
    expect(list[0].priority, 0);
    expect(list[1].priority, 1);
    expect(repo.lastReordered, [list[0].id, list[1].id]);

    // MailNotifier custom category override marks categoryOverridden=true and persists setting
    final mailNotifier = container.read(mailProvider.notifier);
    await mailNotifier.loadPersistedData();
    await mailNotifier.setMessageCategory('m1', 'clients_vip');
    final msg = container.read(mailProvider).messages.first;
    expect(msg.category, 'clients_vip');
    expect(msg.categoryOverridden, isTrue);
    expect(container.read(mailProvider).availableCategories, contains('clients_vip'));
    expect(repo.settings['custom_categories'], contains('clients_vip'));
  });

  testWidgets('RulesDialog shows priority, Duplicate action, and Advanced AND/OR/NOT Group builder', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 900);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo = _RulesFakeRepo()
      ..storedRules.add(
        const MailRule(
          id: 'r1',
          name: 'Sort Vendor',
          conditions: [RuleCondition(field: RuleConditionField.senderDomain, value: 'vendor.io')],
          actions: [RuleAction(type: RuleActionType.applyTag, value: 'tag_vip')],
        ).toJson(),
      );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(
          home: Scaffold(body: RulesDialog()),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('#1'), findsOneWidget);
    expect(find.text('Sort Vendor'), findsOneWidget);
    expect(find.byTooltip('Duplicate rule'), findsOneWidget);

    await tester.tap(find.text('Advanced Rule'));
    await tester.pumpAndSettle();

    expect(find.text('NONE (NOT)'), findsOneWidget);
    expect(find.text('Add OR / AND / NOT Group'), findsOneWidget);
    expect(find.text('Preview Matches'), findsOneWidget);

    await tester.tap(find.text('Add OR / AND / NOT Group'));
    await tester.pumpAndSettle();
    expect(find.text('CONDITION GROUP 1'), findsOneWidget);
  });

  testWidgets('Sidebar shows Rules workspace and Settings separates Rule Maker section', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1400, 1000);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo = _RulesFakeRepo();
    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(
          home: Scaffold(
            body: Row(
              children: [
                SidebarNavigation(showRulesSection: true),
                Expanded(child: SettingsView()),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('RULES'), findsOneWidget);
    expect(find.text('Manage Rules'), findsOneWidget);
    expect(find.text('RULE MAKER'), findsOneWidget);
    expect(find.text('Filters & Rules'), findsOneWidget);

    final container = ProviderScope.containerOf(
      tester.element(find.byType(SidebarNavigation)),
    );
    await tester.tap(find.text('Manage Rules'));
    await tester.pumpAndSettle();
    // Clicking Manage Rules opens the full Rules workspace section.
    expect(container.read(navigationProvider).currentSection, NavSection.rules);
  });
}
