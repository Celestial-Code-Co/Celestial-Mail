import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/receiving_config.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/core/theme/theme_provider.dart';
import 'package:celestial_mail/core/widgets/celestial_popup.dart';
import 'package:celestial_mail/features/navigation/sidebar_navigation.dart';
import 'package:celestial_mail/features/settings/appearance_settings_tab.dart';
import 'package:celestial_mail/features/settings/settings_view.dart';

class _RefinementFakeRepo extends MailRepository {
  final Map<String, String> settings = {};
  Map<String, dynamic> globalConfig = const ReceivingPerformanceConfig().toMap();
  final Map<String, Map<String, dynamic>> accountOverrides = {};
  final List<Map<String, dynamic>> rules = [
    {
      'id': 'r1',
      'name': 'Receipts Filter',
      'enabled': true,
      'priority': 1,
      'match_mode': 'all',
      'conditions': [
        {'field': 'subject', 'operator': 'contains', 'value': 'receipt'},
      ],
      'actions': [
        {'type': 'mark_as_read', 'value': ''},
      ],
    },
  ];
  final List<EmailAccount> accounts = [
    const EmailAccount(
      id: 'acc_1',
      displayName: 'Primary',
      emailAddress: 'primary@example.org',
      providerType: ProviderType.genericImap,
      authMode: AuthMode.plainPassword,
      incomingProtocol: 'imap',
      isActive: true,
      hasCredentials: true,
      autoSyncEnabled: true,
      folders: [
        EmailFolder(id: 'f1', name: 'Inbox', type: FolderType.inbox),
        EmailFolder(id: 'f2', name: 'Sent', type: FolderType.sent),
      ],
    ),
    const EmailAccount(
      id: 'acc_2',
      displayName: 'Work',
      emailAddress: 'work@example.org',
      providerType: ProviderType.genericPop3,
      authMode: AuthMode.plainPassword,
      incomingProtocol: 'pop3',
      isActive: true,
      hasCredentials: true,
      autoSyncEnabled: true,
      folders: [
        EmailFolder(id: 'f3', name: 'Inbox', type: FolderType.inbox),
      ],
    ),
  ];

  @override
  Future<void> initialize() async {}

  @override
  Future<List<EmailAccount>> getAccounts() async => accounts;

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      accounts.firstWhere((a) => a.id == accountId).folders;

  @override
  Future<MailboxCounts> getMailboxCounts() async => const MailboxCounts();

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async => const [];

  @override
  Future<List<EmailTag>> getTags() async => const [];

  @override
  Future<Map<String, String>> getSettings() async =>
      Map<String, String>.from(settings);

  @override
  Future<void> setSetting(String key, String value) async {
    settings[key] = value;
  }

  @override
  Future<List<Map<String, dynamic>>> getMailRules() async =>
      rules.map((r) => Map<String, dynamic>.from(r)).toList();

  @override
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) async {
    final idx = rules.indexWhere((r) => r['id'] == ruleJson['id']);
    if (idx >= 0) {
      rules[idx] = Map<String, dynamic>.from(ruleJson);
    } else {
      rules.add(Map<String, dynamic>.from(ruleJson));
    }
  }

  @override
  Future<void> deleteMailRule(String ruleId) async {
    rules.removeWhere((r) => r['id'] == ruleId);
  }

  @override
  Future<Map<String, dynamic>> getSyncPerformanceConfig([
    String accountId = '',
  ]) async {
    if (accountId.isNotEmpty && accountOverrides.containsKey(accountId)) {
      return {
        'scope': accountId,
        'has_override': true,
        'config': Map<String, dynamic>.from(accountOverrides[accountId]!),
      };
    }
    return {
      'scope': accountId.isEmpty ? 'global' : accountId,
      'has_override': false,
      'config': Map<String, dynamic>.from(globalConfig),
    };
  }

  @override
  Future<Map<String, dynamic>> setSyncPerformanceConfig({
    String? accountId,
    Map<String, dynamic>? config,
  }) async {
    if (accountId == null || accountId.isEmpty) {
      if (config != null) {
        globalConfig = Map<String, dynamic>.from(config);
      }
      return {
        'scope': 'global',
        'has_override': false,
        'config': Map<String, dynamic>.from(globalConfig),
      };
    }
    if (config == null) {
      accountOverrides.remove(accountId);
      return {
        'scope': accountId,
        'has_override': false,
        'config': Map<String, dynamic>.from(globalConfig),
      };
    }
    accountOverrides[accountId] = Map<String, dynamic>.from(config);
    return {
      'scope': accountId,
      'has_override': true,
      'config': Map<String, dynamic>.from(config),
    };
  }

  @override
  Future<void> flushCst() async {}

  @override
  Future<void> startIdleWatchers() async {}

  @override
  List<String> pollIdleUpdates() => const [];

  @override
  SyncProgressSnapshot getSyncProgress() => const SyncProgressSnapshot();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  test('AMOLED theme mode persists without collapsing into dark', () async {
    final repo = _RefinementFakeRepo();
    final container = ProviderContainer(
      overrides: [mailRepositoryProvider.overrideWithValue(repo)],
    );
    addTearDown(container.dispose);

    await container
        .read(themeSettingsProvider.notifier)
        .setCelestialThemeMode(CelestialThemeMode.amoled);
    expect(repo.settings['theme_mode'], 'amoled');
    final s = container.read(themeSettingsProvider);
    expect(s.celestialThemeMode, CelestialThemeMode.amoled);
    expect(s.isAmoledBlack, isTrue);
    expect(CelestialThemePalette.amoled.page, const Color(0xFF000000));
    expect(CelestialThemePalette.amoled.actionText, const Color(0xFFFFFFFF));

    await container.read(themeSettingsProvider.notifier).reloadPersistedSettings();
    final reloaded = container.read(themeSettingsProvider);
    expect(reloaded.celestialThemeMode, CelestialThemeMode.amoled);
    expect(reloaded.isAmoledBlack, isTrue);
  });

  test('ReceivingConfigProvider preserves single source of truth with 60m support', () async {
    final repo = _RefinementFakeRepo();
    final container = ProviderContainer(
      overrides: [mailRepositoryProvider.overrideWithValue(repo)],
    );
    addTearDown(container.dispose);

    final notifier = container.read(receivingConfigProvider.notifier);
    await notifier.loadAllAccounts(['acc_1', 'acc_2']);

    // Global change affects both accounts with no overrides.
    await notifier.setGlobalFrequency(ReceivingFrequency.every60m);
    expect(
      container.read(receivingConfigProvider).effectiveFrequencyFor('acc_1'),
      ReceivingFrequency.every60m,
    );
    expect(
      container.read(receivingConfigProvider).effectiveFrequencyFor('acc_2'),
      ReceivingFrequency.every60m,
    );

    // Override acc_1 does NOT mutate global or acc_2.
    await notifier.setAccountFrequencyOverride('acc_1', ReceivingFrequency.every1m);
    final st = container.read(receivingConfigProvider);
    expect(st.globalConfig.frequency, ReceivingFrequency.every60m);
    expect(st.effectiveFrequencyFor('acc_1'), ReceivingFrequency.every1m);
    expect(st.effectiveFrequencyFor('acc_2'), ReceivingFrequency.every60m);
    expect(st.hasOverride('acc_1'), isTrue);
    expect(st.hasOverride('acc_2'), isFalse);

    // Clearing override returns acc_1 to global inheritance.
    await notifier.clearAccountOverride('acc_1');
    expect(
      container.read(receivingConfigProvider).effectiveFrequencyFor('acc_1'),
      ReceivingFrequency.every60m,
    );
  });

  testWidgets('AppearanceSettingsTab exposes all 4 themes and updates wallpaper preview live', (tester) async {
    tester.view.physicalSize = const Size(1280, 1200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo = _RefinementFakeRepo();
    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: AppearanceSettingsTab(palette: CelestialThemePalette.amoled),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Light'), findsOneWidget);
    expect(find.text('Dark'), findsOneWidget);
    expect(find.text('AMOLED'), findsOneWidget);
    expect(find.text('System'), findsOneWidget);

    await tester.tap(find.text('Ocean'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Ocean · Fill · 100%'), findsOneWidget);

    await tester.tap(find.text('Tile'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Ocean · Tile · 100%'), findsOneWidget);
  });

  testWidgets('CelestialDropdown supports keyboard navigation, Enter select, and Escape dismiss', (tester) async {
    var selected = 5;
    await tester.pumpWidget(
      MaterialApp(
        theme: ThemeData.dark().copyWith(
          extensions: const [CelestialThemeVariant(isAmoled: true)],
        ),
        home: Scaffold(
          body: Center(
            child: StatefulBuilder(
              builder: (context, setState) => CelestialDropdown<int>(
                value: selected,
                options: [
                  for (final f in ReceivingFrequency.values)
                    CelestialDropdownOption(value: f.minutes, label: f.label),
                ],
                onChanged: (v) => setState(() => selected = v),
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Every 5 minutes'), findsOneWidget);
    await tester.tap(find.text('Every 5 minutes'));
    await tester.pumpAndSettle();
    expect(find.text('Every 60 minutes'), findsOneWidget);

    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(selected, 10);
    expect(find.text('Every 10 minutes'), findsOneWidget);

    // Re-open and dismiss with Escape without changing value.
    await tester.tap(find.text('Every 10 minutes'));
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(selected, 10);
  });

  testWidgets('Sidebar removes Contacts/Calendar/Tasks, shows RULES, and opens right-click context menu', (tester) async {
    tester.view.physicalSize = const Size(1280, 900);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo = _RefinementFakeRepo();
    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(
          home: Scaffold(
            body: Row(
              children: [
                SidebarNavigation(),
                Expanded(child: SizedBox()),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Contacts'), findsNothing);
    expect(find.text('Calendar'), findsNothing);
    expect(find.text('Tasks'), findsNothing);
    expect(find.text('CUSTOM FOLDERS'), findsNothing);
    expect(find.text('RULES'), findsOneWidget);
    expect(find.text('Manage Rules'), findsOneWidget);
    expect(find.text('Receipts Filter'), findsOneWidget);

    // Right-click standard Inbox folder
    final inboxFinder = find.text('Inbox');
    await tester.tap(inboxFinder, buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Mark all as read'), findsOneWidget);
    expect(find.text('Refresh folder'), findsOneWidget);
    expect(find.text('Manage folder'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    // Right-click rule entry
    await tester.tap(find.text('Receipts Filter'), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Edit rule'), findsOneWidget);
    expect(find.text('Rename rule'), findsOneWidget);
    expect(find.text('Delete rule'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
  });

  testWidgets('Redesigned About page displays all 7 structured sections', (tester) async {
    tester.view.physicalSize = const Size(1280, 1200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final repo = _RefinementFakeRepo();
    await tester.pumpWidget(
      ProviderScope(
        overrides: [mailRepositoryProvider.overrideWithValue(repo)],
        child: const MaterialApp(
          home: Scaffold(body: SettingsView()),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.text('About'));
    await tester.pumpAndSettle();

    expect(find.text('APPLICATION IDENTITY'), findsOneWidget);
    expect(find.text('VERSION & BUILD INFORMATION'), findsOneWidget);
    expect(find.text('ABOUT THE APPLICATION'), findsOneWidget);
    expect(find.text('PUBLISHER'), findsOneWidget);
    expect(find.text('LEGAL & LICENSES'), findsOneWidget);
    expect(find.text('Celestial Code Co.'), findsOneWidget);
    expect(find.text('Open-source licenses'), findsOneWidget);
    expect(find.text('Privacy Policy'), findsOneWidget);
    expect(find.text('Terms & Conditions'), findsOneWidget);
  });
}
