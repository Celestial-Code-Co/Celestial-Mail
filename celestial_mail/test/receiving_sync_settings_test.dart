import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/features/settings/receiving_sync_settings_card.dart';

class _SyncPerfFakeRepo extends MailRepository {
  Map<String, dynamic> globalConfig = {
    'speed_mode': 'balanced',
    'initial_batch_size': 400,
    'background_batch_size': 150,
    'attachment_batch_size': 25,
    'max_concurrency': 2,
    'sync_interval_minutes': 5,
    'auto_retry': true,
    'retry_delay_ms': 2000,
    'exponential_backoff': true,
    'pause_sync': false,
    'background_sync_enabled': true,
    'attachment_priority': 'normal',
    'fetch_attachments_inline': false,
    'adaptive_batching': false,
  };
  final List<Map<String, dynamic>> savedCalls = [];

  @override
  Future<void> initialize() async {}

  @override
  Future<List<EmailAccount>> getAccounts() async => const [];

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      const [];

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
  Future<Map<String, String>> getSettings() async => const {};

  @override
  Future<Map<String, dynamic>> getSyncPerformanceConfig([
    String accountId = '',
  ]) async => {
    'scope': accountId.isEmpty ? 'global' : accountId,
    'has_override': false,
    'config': Map<String, dynamic>.from(globalConfig),
  };

  @override
  Future<Map<String, dynamic>> setSyncPerformanceConfig({
    String? accountId,
    Map<String, dynamic>? config,
  }) async {
    savedCalls.add({
      'accountId': accountId,
      'config': config == null ? null : Map<String, dynamic>.from(config),
    });
    if (config != null) {
      globalConfig = Map<String, dynamic>.from(config);
    }
    return {
      'scope': accountId ?? 'global',
      'has_override': accountId != null && config != null,
      'config': Map<String, dynamic>.from(globalConfig),
    };
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  testWidgets(
    'ReceivingSyncSettingsCard renders all 5 speed modes and persists preset changes',
    (tester) async {
      tester.view.physicalSize = const Size(1400, 1200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);

      final repo = _SyncPerfFakeRepo();
      await tester.pumpWidget(
        ProviderScope(
          overrides: [mailRepositoryProvider.overrideWithValue(repo)],
          child: const MaterialApp(
            home: Scaffold(
              body: SingleChildScrollView(child: ReceivingSyncSettingsCard()),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.textContaining('Economy'), findsOneWidget);
      expect(find.textContaining('Balanced'), findsOneWidget);
      expect(find.textContaining('Fast'), findsOneWidget);
      expect(find.textContaining('Maximum'), findsOneWidget);
      expect(find.textContaining('Custom'), findsWidgets);
      expect(find.text('400'), findsWidgets);

      await tester.tap(find.text('Fast (800 batch · 3 workers)'));
      await tester.pumpAndSettle();

      expect(repo.savedCalls, isNotEmpty);
      expect(repo.savedCalls.last['config']['speed_mode'], 'fast');
      expect(repo.savedCalls.last['config']['initial_batch_size'], 800);
      expect(repo.savedCalls.last['config']['max_concurrency'], 3);
      expect(repo.savedCalls.last['config']['adaptive_batching'], true);
    },
  );
}
