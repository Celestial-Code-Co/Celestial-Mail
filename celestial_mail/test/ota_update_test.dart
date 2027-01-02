import 'package:celestial_mail/app.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/core/updates/update_service.dart';
import 'package:celestial_mail/features/navigation/navigation_provider.dart';
import 'package:celestial_mail/features/settings/settings_view.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _FakeUpdateBackend implements UpdateBackend {
  Map<String, dynamic> stateMap;
  final List<String> calls = [];

  _FakeUpdateBackend({Map<String, dynamic>? initial})
      : stateMap = initial ??
            {
              'phase': 'idle',
              'channel': 'stable',
              'auto_check': true,
              'installed_version': '2.0.0',
              'installed_build': 1,
              'rust_engine_version': '0.1.0',
              'os': 'windows',
              'arch': 'x64',
              'has_trusted_key': true,
              'available_version': null,
              'asset_size_bytes': 0,
              'downloaded_bytes': 0,
              'progress_fraction': 0.0,
              'staged_ready': false,
              'last_checked_at_ms': 0,
              'message': 'Ready to check for updates.',
            };

  @override
  bool get isSupported => true;

  @override
  Map<String, dynamic>? getStatus() => Map<String, dynamic>.from(stateMap);

  @override
  Map<String, dynamic> setChannel(String channel) {
    calls.add('setChannel:$channel');
    stateMap = {
      ...stateMap,
      'channel': channel,
      'phase': 'idle',
      'available_version': null,
      'staged_ready': false,
      'message': 'Switched update channel to $channel.',
    };
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> setAutoCheck(bool enabled) {
    calls.add('setAutoCheck:$enabled');
    stateMap = {...stateMap, 'auto_check': enabled};
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> checkForUpdates() {
    calls.add('check');
    stateMap = {
      ...stateMap,
      'phase': 'available',
      'available_version': '2.1.0',
      'asset_file_name': 'CelestialMail-Setup-2.1.0.exe',
      'asset_size_bytes': 20 * 1024 * 1024,
      'message': 'CELESTIAL Mail 2.1.0 is available on ${stateMap['channel']}.',
    };
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> downloadUpdate() {
    calls.add('download');
    stateMap = {
      ...stateMap,
      'phase': 'ready_to_install',
      'available_version': '2.1.0',
      'downloaded_bytes': 20 * 1024 * 1024,
      'progress_fraction': 1.0,
      'staged_ready': true,
      'message': 'Update 2.1.0 verified and ready to install.',
    };
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> cancelDownload() {
    calls.add('cancel');
    stateMap = {...stateMap, 'phase': 'available'};
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> deferUpdate() {
    calls.add('defer');
    stateMap = {
      ...stateMap,
      'phase': 'deferred',
      'deferred_version': stateMap['available_version'],
      'message': 'Update deferred until later.',
    };
    return Map<String, dynamic>.from(stateMap);
  }

  @override
  Map<String, dynamic> installUpdate({required bool restartAfter}) {
    calls.add('install:$restartAfter');
    stateMap = {
      ...stateMap,
      'phase': 'installing',
      'rollback_available_version': '2.0.0',
      'message': 'Update 2.1.0 scheduled.',
    };
    return {
      'message': 'Update 2.1.0 verified and scheduled.',
      'status': Map<String, dynamic>.from(stateMap),
    };
  }
}

void main() {
  test('UpdateNotifier handles check, channel switch, download, defer, and install',
      () async {
    final fake = _FakeUpdateBackend(
      initial: {
        'phase': 'up_to_date',
        'channel': 'stable',
        'auto_check': true,
        'installed_version': '2.0.0',
        'installed_build': 1,
        'rust_engine_version': '0.1.0',
        'os': 'windows',
        'arch': 'x64',
        'has_trusted_key': true,
        'asset_size_bytes': 0,
        'downloaded_bytes': 0,
        'progress_fraction': 0.0,
        'staged_ready': false,
        'last_checked_at_ms': 1000,
        'message': 'Up to date.',
      },
    );

    final container = ProviderContainer(
      overrides: [updateBackendProvider.overrideWithValue(fake)],
    );
    addTearDown(container.dispose);

    final notifier = container.read(updateServiceProvider.notifier);
    notifier.refreshStatus(triggerAutoCheck: false);
    expect(container.read(updateServiceProvider).status.phase, 'up_to_date');
    expect(container.read(updateServiceProvider).showBanner, isFalse);

    notifier.checkForUpdates();
    var state = container.read(updateServiceProvider);
    expect(state.status.phase, 'available');
    expect(state.status.availableVersion, '2.1.0');
    expect(state.showBanner, isTrue);

    notifier.dismissBanner();
    expect(container.read(updateServiceProvider).showBanner, isFalse);

    notifier.setChannel('beta');
    expect(container.read(updateServiceProvider).status.channel, 'beta');
    expect(container.read(updateServiceProvider).status.phase, 'idle');

    notifier.setAutoCheck(false);
    expect(container.read(updateServiceProvider).status.autoCheck, isFalse);

    notifier.checkForUpdates();
    notifier.downloadUpdate();
    state = container.read(updateServiceProvider);
    expect(state.status.isReadyToInstall, isTrue);
    expect(state.showBanner, isTrue);

    notifier.deferUpdate();
    expect(container.read(updateServiceProvider).status.phase, 'deferred');
    expect(container.read(updateServiceProvider).showBanner, isFalse);

    notifier.installUpdate(restartAfter: true);
    state = container.read(updateServiceProvider);
    expect(state.status.phase, 'installing');
    expect(state.status.rollbackAvailableVersion, '2.0.0');
    expect(state.actionNotice, contains('verified and scheduled'));
  });

  testWidgets('About tab displays SOFTWARE UPDATES card in AMOLED mode',
      (tester) async {
    tester.view.physicalSize = const Size(1400, 1100);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final fake = _FakeUpdateBackend(
      initial: {
        'phase': 'idle',
        'channel': 'stable',
        'auto_check': true,
        'installed_version': '2.0.0',
        'installed_build': 1,
        'rust_engine_version': '0.1.0',
        'os': 'windows',
        'arch': 'x64',
        'has_trusted_key': false,
        'asset_size_bytes': 0,
        'downloaded_bytes': 0,
        'progress_fraction': 0.0,
        'staged_ready': false,
        'last_checked_at_ms': 0,
        'message': 'Ready to check for updates.',
      },
    );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [updateBackendProvider.overrideWithValue(fake)],
        child: Consumer(
          builder: (context, ref, _) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              ref.read(navigationProvider.notifier).openSettings(tab: 'about');
            });
            return MaterialApp(
              themeMode: ThemeMode.dark,
              darkTheme: ThemeData.dark().copyWith(
                extensions: const [CelestialThemeVariant(isAmoled: true)],
              ),
              home: const Scaffold(body: SettingsView()),
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('SOFTWARE UPDATES'), findsOneWidget);
    expect(find.text('Signed Serverless OTA Updates'), findsOneWidget);
    expect(find.text('Check for Updates'), findsOneWidget);
    expect(find.text('v2.0.0 (Build 1) · engine v0.1.0'), findsOneWidget);
    expect(
      find.textContaining('No Ed25519 release public key is embedded'),
      findsOneWidget,
    );
    expect(find.text('Stable'), findsOneWidget);
  });

  test('UpdateServiceState exposes banner only for actionable phases', () {
    expect(
      const UpdateServiceState(
        status: UpdateStatus(phase: 'available', availableVersion: '2.1.0'),
      ).showBanner,
      isTrue,
    );
    expect(
      const UpdateServiceState(
        status: UpdateStatus(
          phase: 'ready_to_install',
          availableVersion: '2.1.0',
          stagedReady: true,
        ),
      ).showBanner,
      isTrue,
    );
    expect(
      const UpdateServiceState(
        status: UpdateStatus(phase: 'up_to_date'),
      ).showBanner,
      isFalse,
    );
    expect(
      const UpdateServiceState(
        status: UpdateStatus(phase: 'deferred', availableVersion: '2.1.0'),
      ).showBanner,
      isFalse,
    );
    expect(
      const UpdateServiceState(
        status: UpdateStatus(phase: 'scheduled', pendingInstallVersion: '2.1.0'),
      ).showBanner,
      isFalse,
    );
    expect(
      const UpdateServiceState(
        status: UpdateStatus(
          phase: 'install_failed',
          lastError: 'Installer exited with code 1603',
        ),
      ).showBanner,
      isTrue,
    );
    final confirmedStatus = UpdateStatus.fromJson({
      'phase': 'installed',
      'installed_version': '2.1.0',
      'installed_build': 2,
      'rust_engine_version': '0.1.0',
      'install_outcome': 'confirmed_installed',
      'state_corrupted': false,
      'recovery_required': false,
      'persistence_error': null,
      'quarantined_state_files': const [],
    });
    expect(confirmedStatus.installOutcome, 'confirmed_installed');
    expect(confirmedStatus.recoveryRequired, isFalse);

    final lockedStatus = UpdateStatus.fromJson({
      'phase': 'error',
      'installed_version': '2.0.0',
      'installed_build': 1,
      'rust_engine_version': '0.1.0',
      'state_corrupted': true,
      'recovery_required': true,
      'persistence_error': 'disk read-only',
      'quarantined_state_files': ['state.json.corrupt-123'],
      'anchor_protection_mode': 'vault_corrupted',
      'trust_store_backend': 'linux_secret_service',
      'trust_store_error': 'VAULT_SECRET_CORRUPTED: bad hex',
      'require_authenticated_trust_store': true,
      'recovery_generation': 4,
      'last_recovery_mode': 'signed_manifest',
      'pending_recovery_state': 'prepared',
      'pending_recovery_target_generation': 5,
    });
    expect(lockedStatus.recoveryRequired, isTrue);
    expect(lockedStatus.persistenceError, 'disk read-only');
    expect(lockedStatus.quarantinedStateFiles, ['state.json.corrupt-123']);
    expect(lockedStatus.anchorProtectionMode, 'vault_corrupted');
    expect(lockedStatus.trustStoreBackend, 'linux_secret_service');
    expect(lockedStatus.trustStoreError, contains('bad hex'));
    expect(lockedStatus.requireAuthenticatedTrustStore, isTrue);
    expect(lockedStatus.recoveryGeneration, 4);
    expect(lockedStatus.lastRecoveryMode, 'signed_manifest');
    expect(lockedStatus.pendingRecoveryState, 'prepared');
    expect(lockedStatus.pendingRecoveryTargetGeneration, 5);
    expect(CelestialThemePalette.amoled.page, const Color(0xFF000000));
    expect(ThemeMode.system, isNotNull);
    expect(CelestialMailApp, isNotNull);
  });

  testWidgets('About tab surfaces replay-anchor protection and fail-closed warning',
      (tester) async {
    tester.view.physicalSize = const Size(1400, 1100);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final fake = _FakeUpdateBackend(
      initial: {
        'phase': 'error',
        'channel': 'stable',
        'auto_check': true,
        'installed_version': '2.0.0',
        'installed_build': 1,
        'rust_engine_version': '0.1.0',
        'os': 'linux',
        'arch': 'x64',
        'has_trusted_key': true,
        'state_corrupted': true,
        'recovery_required': true,
        'anchor_protection_mode': 'unauthenticated_local',
        'trust_store_backend': 'linux_secret_service',
        'trust_store_error': 'Secret Service daemon unreachable',
        'require_authenticated_trust_store': true,
        'recovery_generation': 2,
        'last_recovery_mode': 'external_trusted_floor',
        'message': 'Locked fail-closed.',
      },
    );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [updateBackendProvider.overrideWithValue(fake)],
        child: Consumer(
          builder: (context, ref, _) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              ref.read(navigationProvider.notifier).openSettings(tab: 'about');
            });
            return MaterialApp(
              themeMode: ThemeMode.dark,
              darkTheme: ThemeData.dark().copyWith(
                extensions: const [CelestialThemeVariant(isAmoled: true)],
              ),
              home: const Scaffold(body: SettingsView()),
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Replay-Anchor Protection'), findsOneWidget);
    expect(
      find.text('Unavailable — Fail-Closed (linux_secret_service)'),
      findsOneWidget,
    );
    expect(
      find.textContaining('Secret Service daemon unreachable'),
      findsOneWidget,
    );
    expect(find.text('2 (external_trusted_floor)'), findsOneWidget);
    expect(
      find.textContaining('Explicit authorized recovery is required'),
      findsOneWidget,
    );
    final checkBtn = tester.widget<OutlinedButton>(
      find.widgetWithText(OutlinedButton, 'Check for Updates'),
    );
    expect(checkBtn.onPressed, isNull);
  });

  test('UpdateStatus.copyWith preserves recovery fields and blocks auto-check when pending', () {
    const base = UpdateStatus(
      phase: 'idle',
      autoCheck: true,
      hasTrustedKey: true,
      stateCorrupted: false,
      recoveryRequired: false,
      anchorProtectionMode: 'os_vault_hmac',
      trustStoreBackend: 'windows_credential_manager',
      trustStoreError: 'vault busy',
      requireAuthenticatedTrustStore: true,
      recoveryGeneration: 3,
      lastRecoveryMode: 'signed_manifest',
      pendingRecoveryState: 'ledger_staged',
      pendingRecoveryTargetGeneration: 4,
    );
    final updated = base.copyWith(message: 'Refreshed message');
    expect(updated.pendingRecoveryState, 'ledger_staged');
    expect(updated.pendingRecoveryTargetGeneration, 4);
    expect(updated.recoveryRequired, isFalse);
    expect(updated.anchorProtectionMode, 'os_vault_hmac');
    expect(updated.trustStoreBackend, 'windows_credential_manager');
    expect(updated.trustStoreError, 'vault busy');
    expect(updated.requireAuthenticatedTrustStore, isTrue);
    expect(updated.recoveryGeneration, 3);
    expect(updated.lastRecoveryMode, 'signed_manifest');
    expect(updated.message, 'Refreshed message');

    // Auto-check MUST NOT fire when pending_recovery_state is non-null even if
    // state_corrupted and recovery_required are false.
    final fake = _FakeUpdateBackend(
      initial: {
        'phase': 'idle',
        'channel': 'stable',
        'auto_check': true,
        'installed_version': '2.0.0',
        'installed_build': 1,
        'rust_engine_version': '0.1.0',
        'os': 'windows',
        'arch': 'x64',
        'has_trusted_key': true,
        'state_corrupted': false,
        'recovery_required': false,
        'anchor_protection_mode': 'os_vault_hmac',
        'trust_store_backend': 'windows_credential_manager',
        'require_authenticated_trust_store': true,
        'pending_recovery_state': 'prepared',
        'pending_recovery_target_generation': 2,
        'message': 'Pending recovery.',
      },
    );
    final container = ProviderContainer(
      overrides: [updateBackendProvider.overrideWithValue(fake)],
    );
    addTearDown(container.dispose);
    container.read(updateServiceProvider.notifier).refreshStatus(triggerAutoCheck: true);
    expect(fake.calls, isNot(contains('check')));
  });

  testWidgets('About tab locks UI and surfaces warning for every pending recovery state',
      (tester) async {
    tester.view.physicalSize = const Size(1400, 1100);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    for (final pendingState in [
      'prepared',
      'key_stored',
      'ledger_staged',
      'ledger_promoted',
      'finalizing_pin_promoted',
      'vault_committed',
    ]) {
      final fake = _FakeUpdateBackend(
        initial: {
          'phase': 'idle',
          'channel': 'stable',
          'auto_check': true,
          'installed_version': '2.0.0',
          'installed_build': 1,
          'rust_engine_version': '0.1.0',
          'os': 'windows',
          'arch': 'x64',
          'has_trusted_key': true,
          'state_corrupted': false,
          'recovery_required': false,
          'anchor_protection_mode': 'os_vault_hmac',
          'trust_store_backend': 'windows_credential_manager',
          'require_authenticated_trust_store': true,
          'pending_recovery_state': pendingState,
          'pending_recovery_target_generation': 7,
          'message': 'Recovery pending.',
        },
      );
      await tester.pumpWidget(
        ProviderScope(
          key: ValueKey('pending-$pendingState'),
          overrides: [updateBackendProvider.overrideWithValue(fake)],
          child: Consumer(
            builder: (context, ref, _) {
              WidgetsBinding.instance.addPostFrameCallback((_) {
                ref.read(navigationProvider.notifier).openSettings(tab: 'about');
              });
              return MaterialApp(
                themeMode: ThemeMode.dark,
                darkTheme: ThemeData.dark().copyWith(
                  extensions: const [CelestialThemeVariant(isAmoled: true)],
                ),
                home: const Scaffold(body: SettingsView()),
              );
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Pending Recovery Transaction'), findsOneWidget);
      expect(find.text('$pendingState (target gen 7)'), findsOneWidget);
      expect(
        find.textContaining('recovery transaction ($pendingState) is pending'),
        findsOneWidget,
      );
      final checkBtn = tester.widget<OutlinedButton>(
        find.widgetWithText(OutlinedButton, 'Check for Updates'),
      );
      expect(checkBtn.onPressed, isNull);
    }
  });
}
