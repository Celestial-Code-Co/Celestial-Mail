import 'dart:async';

import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../rust/native_mail_service.dart';

class UpdateStatus {
  final String phase;
  final String channel;
  final bool autoCheck;
  final String installedVersion;
  final int installedBuild;
  final String rustEngineVersion;
  final String os;
  final String arch;
  final bool hasTrustedKey;
  final String? availableVersion;
  final int? availableBuild;
  final String? availableEngineVersion;
  final String releaseNotes;
  final bool critical;
  final String? assetFileName;
  final String? assetPackageKind;
  final int assetSizeBytes;
  final int downloadedBytes;
  final double progressFraction;
  final bool stagedReady;
  final String? deferredVersion;
  final int lastCheckedAtMs;
  final String? lastError;
  final String message;
  final String? rollbackAvailableVersion;
  final String? pendingInstallVersion;
  final String? installOutcome;
  final bool stateCorrupted;
  final bool recoveryRequired;
  final String? persistenceError;
  final List<String> quarantinedStateFiles;
  final String anchorProtectionMode;
  final String trustStoreBackend;
  final String? trustStoreError;
  final bool requireAuthenticatedTrustStore;
  final int recoveryGeneration;
  final String? lastRecoveryMode;
  final String? pendingRecoveryState;
  final int? pendingRecoveryTargetGeneration;

  const UpdateStatus({
    this.phase = 'idle',
    this.channel = 'stable',
    this.autoCheck = true,
    this.installedVersion = '2.0.0',
    this.installedBuild = 1,
    this.rustEngineVersion = '0.1.0',
    this.os = 'windows',
    this.arch = 'x64',
    this.hasTrustedKey = false,
    this.availableVersion,
    this.availableBuild,
    this.availableEngineVersion,
    this.releaseNotes = '',
    this.critical = false,
    this.assetFileName,
    this.assetPackageKind,
    this.assetSizeBytes = 0,
    this.downloadedBytes = 0,
    this.progressFraction = 0.0,
    this.stagedReady = false,
    this.deferredVersion,
    this.lastCheckedAtMs = 0,
    this.lastError,
    this.message = 'Ready to check for updates.',
    this.rollbackAvailableVersion,
    this.pendingInstallVersion,
    this.installOutcome,
    this.stateCorrupted = false,
    this.recoveryRequired = false,
    this.persistenceError,
    this.quarantinedStateFiles = const [],
    this.anchorProtectionMode = 'unauthenticated_local',
    this.trustStoreBackend = 'unavailable',
    this.trustStoreError,
    this.requireAuthenticatedTrustStore = false,
    this.recoveryGeneration = 0,
    this.lastRecoveryMode,
    this.pendingRecoveryState,
    this.pendingRecoveryTargetGeneration,
  });

  bool get isBusy =>
      phase == 'checking' || phase == 'downloading' || phase == 'verifying';
  bool get hasUpdateAvailable =>
      phase == 'available' ||
      phase == 'downloading' ||
      phase == 'verifying' ||
      phase == 'ready_to_install' ||
      phase == 'deferred';
  bool get isReadyToInstall => phase == 'ready_to_install' && stagedReady;

  factory UpdateStatus.fromJson(Map<String, dynamic> map) {
    return UpdateStatus(
      phase: map['phase'] as String? ?? 'idle',
      channel: map['channel'] as String? ?? 'stable',
      autoCheck: map['auto_check'] as bool? ?? true,
      installedVersion: map['installed_version'] as String? ?? '2.0.0',
      installedBuild: (map['installed_build'] as num?)?.toInt() ?? 1,
      rustEngineVersion: map['rust_engine_version'] as String? ?? '0.1.0',
      os: map['os'] as String? ?? 'windows',
      arch: map['arch'] as String? ?? 'x64',
      hasTrustedKey: map['has_trusted_key'] as bool? ?? false,
      availableVersion: map['available_version'] as String?,
      availableBuild: (map['available_build'] as num?)?.toInt(),
      availableEngineVersion: map['available_engine_version'] as String?,
      releaseNotes: map['release_notes'] as String? ?? '',
      critical: map['critical'] as bool? ?? false,
      assetFileName: map['asset_file_name'] as String?,
      assetPackageKind: map['asset_package_kind'] as String?,
      assetSizeBytes: (map['asset_size_bytes'] as num?)?.toInt() ?? 0,
      downloadedBytes: (map['downloaded_bytes'] as num?)?.toInt() ?? 0,
      progressFraction: (map['progress_fraction'] as num?)?.toDouble() ?? 0.0,
      stagedReady: map['staged_ready'] as bool? ?? false,
      deferredVersion: map['deferred_version'] as String?,
      lastCheckedAtMs: (map['last_checked_at_ms'] as num?)?.toInt() ?? 0,
      lastError: map['last_error'] as String?,
      message: map['message'] as String? ?? '',
      rollbackAvailableVersion: map['rollback_available_version'] as String?,
      pendingInstallVersion: map['pending_install_version'] as String?,
      installOutcome: map['install_outcome'] as String?,
      stateCorrupted: map['state_corrupted'] as bool? ?? false,
      recoveryRequired: map['recovery_required'] as bool? ?? false,
      persistenceError: map['persistence_error'] as String?,
      quarantinedStateFiles: (map['quarantined_state_files'] as List<dynamic>?)
              ?.map((e) => e.toString())
              .toList() ??
          const [],
      anchorProtectionMode:
          map['anchor_protection_mode'] as String? ?? 'unauthenticated_local',
      trustStoreBackend: map['trust_store_backend'] as String? ?? 'unavailable',
      trustStoreError: map['trust_store_error'] as String?,
      requireAuthenticatedTrustStore:
          map['require_authenticated_trust_store'] as bool? ?? false,
      recoveryGeneration: (map['recovery_generation'] as num?)?.toInt() ?? 0,
      lastRecoveryMode: map['last_recovery_mode'] as String?,
      pendingRecoveryState: map['pending_recovery_state'] as String?,
      pendingRecoveryTargetGeneration:
          (map['pending_recovery_target_generation'] as num?)?.toInt(),
    );
  }

  UpdateStatus copyWith({
    String? phase,
    String? channel,
    bool? autoCheck,
    String? availableVersion,
    bool clearAvailable = false,
    double? progressFraction,
    bool? stagedReady,
    String? deferredVersion,
    String? lastError,
    bool clearError = false,
    String? message,
    bool? stateCorrupted,
  }) {
    return UpdateStatus(
      phase: phase ?? this.phase,
      channel: channel ?? this.channel,
      autoCheck: autoCheck ?? this.autoCheck,
      installedVersion: installedVersion,
      installedBuild: installedBuild,
      rustEngineVersion: rustEngineVersion,
      os: os,
      arch: arch,
      hasTrustedKey: hasTrustedKey,
      availableVersion: clearAvailable
          ? null
          : (availableVersion ?? this.availableVersion),
      availableBuild: availableBuild,
      availableEngineVersion: availableEngineVersion,
      releaseNotes: releaseNotes,
      critical: critical,
      assetFileName: assetFileName,
      assetPackageKind: assetPackageKind,
      assetSizeBytes: assetSizeBytes,
      downloadedBytes: downloadedBytes,
      progressFraction: progressFraction ?? this.progressFraction,
      stagedReady: stagedReady ?? this.stagedReady,
      deferredVersion: deferredVersion ?? this.deferredVersion,
      lastCheckedAtMs: lastCheckedAtMs,
      lastError: clearError ? null : (lastError ?? this.lastError),
      message: message ?? this.message,
      rollbackAvailableVersion: rollbackAvailableVersion,
      pendingInstallVersion: pendingInstallVersion,
      installOutcome: installOutcome,
      stateCorrupted: stateCorrupted ?? this.stateCorrupted,
      recoveryRequired: recoveryRequired,
      persistenceError: persistenceError,
      quarantinedStateFiles: quarantinedStateFiles,
      anchorProtectionMode: anchorProtectionMode,
      trustStoreBackend: trustStoreBackend,
      trustStoreError: trustStoreError,
      requireAuthenticatedTrustStore: requireAuthenticatedTrustStore,
      recoveryGeneration: recoveryGeneration,
      lastRecoveryMode: lastRecoveryMode,
      pendingRecoveryState: pendingRecoveryState,
      pendingRecoveryTargetGeneration: pendingRecoveryTargetGeneration,
    );
  }
}

class UpdateServiceState {
  final UpdateStatus status;
  final bool supported;
  final bool bannerDismissed;
  final String? actionNotice;

  const UpdateServiceState({
    this.status = const UpdateStatus(),
    this.supported = true,
    this.bannerDismissed = false,
    this.actionNotice,
  });

  bool get showBanner =>
      !bannerDismissed &&
      (status.phase == 'available' ||
          status.phase == 'ready_to_install' ||
          status.phase == 'install_failed');

  UpdateServiceState copyWith({
    UpdateStatus? status,
    bool? supported,
    bool? bannerDismissed,
    String? actionNotice,
    bool clearNotice = false,
  }) {
    return UpdateServiceState(
      status: status ?? this.status,
      supported: supported ?? this.supported,
      bannerDismissed: bannerDismissed ?? this.bannerDismissed,
      actionNotice: clearNotice ? null : (actionNotice ?? this.actionNotice),
    );
  }
}

abstract class UpdateBackend {
  bool get isSupported;
  Map<String, dynamic>? getStatus();
  Map<String, dynamic> setChannel(String channel);
  Map<String, dynamic> setAutoCheck(bool enabled);
  Map<String, dynamic> checkForUpdates();
  Map<String, dynamic> downloadUpdate();
  Map<String, dynamic> cancelDownload();
  Map<String, dynamic> deferUpdate();
  Map<String, dynamic> installUpdate({required bool restartAfter});
}

class NativeUpdateBackend implements UpdateBackend {
  const NativeUpdateBackend();

  @override
  bool get isSupported => NativeMailService.instance.supportsOtaUpdates;

  @override
  Map<String, dynamic>? getStatus() =>
      NativeMailService.instance.getUpdateStatus();

  @override
  Map<String, dynamic> setChannel(String channel) =>
      NativeMailService.instance.setUpdateChannel(channel);

  @override
  Map<String, dynamic> setAutoCheck(bool enabled) =>
      NativeMailService.instance.setUpdateAutoCheck(enabled);

  @override
  Map<String, dynamic> checkForUpdates() =>
      NativeMailService.instance.checkForUpdates();

  @override
  Map<String, dynamic> downloadUpdate() =>
      NativeMailService.instance.downloadUpdate();

  @override
  Map<String, dynamic> cancelDownload() =>
      NativeMailService.instance.cancelUpdateDownload();

  @override
  Map<String, dynamic> deferUpdate() =>
      NativeMailService.instance.deferUpdate();

  @override
  Map<String, dynamic> installUpdate({required bool restartAfter}) =>
      NativeMailService.instance.installUpdate(restartAfter: restartAfter);
}

final updateBackendProvider = Provider<UpdateBackend>((ref) {
  return const NativeUpdateBackend();
});

class UpdateNotifier extends Notifier<UpdateServiceState> {
  Timer? _pollTimer;
  bool _didAutoCheck = false;

  @override
  UpdateServiceState build() {
    ref.onDispose(() {
      _pollTimer?.cancel();
      _pollTimer = null;
    });
    Future.microtask(refreshStatus);
    return const UpdateServiceState();
  }

  UpdateBackend get _backend => ref.read(updateBackendProvider);

  void refreshStatus({bool triggerAutoCheck = true}) {
    if (!_backend.isSupported) {
      state = state.copyWith(
        supported: false,
        status: const UpdateStatus(
          message: 'OTA updates unavailable in this native engine build.',
        ),
      );
      return;
    }
    try {
      final raw = _backend.getStatus();
      if (raw == null) return;
      final parsed = UpdateStatus.fromJson(raw);
      state = state.copyWith(supported: true, status: parsed);
      _syncPolling(parsed);
      if (triggerAutoCheck &&
          !_didAutoCheck &&
          parsed.autoCheck &&
          parsed.hasTrustedKey &&
          !parsed.stateCorrupted &&
          !parsed.recoveryRequired &&
          parsed.pendingRecoveryState == null &&
          parsed.persistenceError == null &&
          parsed.anchorProtectionMode != 'vault_corrupted' &&
          !(parsed.requireAuthenticatedTrustStore &&
              parsed.anchorProtectionMode != 'os_vault_hmac') &&
          parsed.phase == 'idle') {
        _didAutoCheck = true;
        checkForUpdates();
      }
    } catch (e) {
      state = state.copyWith(
        status: state.status.copyWith(phase: 'error', lastError: '$e', message: '$e'),
      );
    }
  }

  void _syncPolling(UpdateStatus status) {
    if (status.isBusy) {
      _pollTimer ??= Timer.periodic(
        const Duration(milliseconds: 300),
        (_) => refreshStatus(triggerAutoCheck: false),
      );
    } else {
      _pollTimer?.cancel();
      _pollTimer = null;
    }
  }

  void setChannel(String channel) {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.setChannel(channel);
      final parsed = UpdateStatus.fromJson(raw);
      state = state.copyWith(
        status: parsed,
        bannerDismissed: false,
        clearNotice: true,
      );
      _syncPolling(parsed);
    } catch (e) {
      state = state.copyWith(actionNotice: 'Failed to switch channel: $e');
    }
  }

  void setAutoCheck(bool enabled) {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.setAutoCheck(enabled);
      state = state.copyWith(status: UpdateStatus.fromJson(raw));
    } catch (e) {
      state = state.copyWith(actionNotice: 'Failed to update preference: $e');
    }
  }

  void checkForUpdates() {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.checkForUpdates();
      final parsed = UpdateStatus.fromJson(raw);
      state = state.copyWith(
        status: parsed,
        bannerDismissed: false,
        clearNotice: true,
      );
      _syncPolling(parsed);
    } catch (e) {
      state = state.copyWith(
        status: state.status.copyWith(
          phase: 'error',
          lastError: '$e',
          message: 'Update check failed: $e',
        ),
      );
    }
  }

  void downloadUpdate() {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.downloadUpdate();
      final parsed = UpdateStatus.fromJson(raw);
      state = state.copyWith(
        status: parsed,
        bannerDismissed: false,
        clearNotice: true,
      );
      _syncPolling(parsed);
    } catch (e) {
      state = state.copyWith(actionNotice: 'Download failed: $e');
    }
  }

  void cancelDownload() {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.cancelDownload();
      final parsed = UpdateStatus.fromJson(raw);
      state = state.copyWith(status: parsed);
      _syncPolling(parsed);
    } catch (_) {}
  }

  void deferUpdate() {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.deferUpdate();
      state = state.copyWith(
        status: UpdateStatus.fromJson(raw),
        bannerDismissed: true,
      );
    } catch (_) {}
  }

  void dismissBanner() {
    state = state.copyWith(bannerDismissed: true);
  }

  void installUpdate({bool restartAfter = true}) {
    if (!_backend.isSupported) return;
    try {
      final raw = _backend.installUpdate(restartAfter: restartAfter);
      final statusMap = raw['status'] as Map<String, dynamic>?;
      final msg = raw['message'] as String? ?? 'Update scheduled.';
      state = state.copyWith(
        status: statusMap != null ? UpdateStatus.fromJson(statusMap) : state.status,
        actionNotice: msg,
      );
    } catch (e) {
      state = state.copyWith(actionNotice: 'Install failed: $e');
    }
  }
}

final updateServiceProvider =
    NotifierProvider<UpdateNotifier, UpdateServiceState>(UpdateNotifier.new);
