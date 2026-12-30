import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../repositories/mail_repository.dart';

/// Canonical receiving frequency options shared by General Settings,
/// Account Settings, Receiving & Sync Performance, and the background scheduler.
enum ReceivingFrequency {
  every1m(1, 'Every 1 minute'),
  every5m(5, 'Every 5 minutes'),
  every10m(10, 'Every 10 minutes'),
  every15m(15, 'Every 15 minutes'),
  every30m(30, 'Every 30 minutes'),
  every60m(60, 'Every 60 minutes'),
  manual(0, 'Manual only');

  final int minutes;
  final String label;
  const ReceivingFrequency(this.minutes, this.label);

  Duration? get duration => minutes > 0 ? Duration(minutes: minutes) : null;

  static ReceivingFrequency fromMinutes(int minutes) {
    for (final freq in ReceivingFrequency.values) {
      if (freq.minutes == minutes) return freq;
    }
    if (minutes <= 0) return ReceivingFrequency.manual;
    if (minutes < 3) return ReceivingFrequency.every1m;
    if (minutes < 8) return ReceivingFrequency.every5m;
    if (minutes < 13) return ReceivingFrequency.every10m;
    if (minutes < 23) return ReceivingFrequency.every15m;
    if (minutes < 45) return ReceivingFrequency.every30m;
    return ReceivingFrequency.every60m;
  }

  static ReceivingFrequency fromLabel(String raw) {
    final normalized = raw.trim().toLowerCase();
    for (final freq in ReceivingFrequency.values) {
      if (freq.label.toLowerCase() == normalized) return freq;
    }
    if (normalized.contains('manual')) return ReceivingFrequency.manual;
    if (normalized.contains('60') || normalized.contains('hour')) {
      return ReceivingFrequency.every60m;
    }
    if (normalized.contains('30')) return ReceivingFrequency.every30m;
    if (normalized.contains('15')) return ReceivingFrequency.every15m;
    if (normalized.contains('10')) return ReceivingFrequency.every10m;
    if (normalized.contains('1 ')) return ReceivingFrequency.every1m;
    return ReceivingFrequency.every5m;
  }
}

class ReceivingPerformanceConfig {
  final String speedMode;
  final int initialBatchSize;
  final int backgroundBatchSize;
  final int attachmentBatchSize;
  final int maxConcurrency;
  final int syncIntervalMinutes;
  final bool autoRetry;
  final int retryDelayMs;
  final bool exponentialBackoff;
  final bool pauseSync;
  final bool backgroundSyncEnabled;
  final String attachmentPriority;
  final bool fetchAttachmentsInline;
  final bool adaptiveBatching;

  const ReceivingPerformanceConfig({
    this.speedMode = 'balanced',
    this.initialBatchSize = 400,
    this.backgroundBatchSize = 150,
    this.attachmentBatchSize = 25,
    this.maxConcurrency = 2,
    this.syncIntervalMinutes = 5,
    this.autoRetry = true,
    this.retryDelayMs = 2000,
    this.exponentialBackoff = true,
    this.pauseSync = false,
    this.backgroundSyncEnabled = true,
    this.attachmentPriority = 'normal',
    this.fetchAttachmentsInline = false,
    this.adaptiveBatching = false,
  });

  ReceivingFrequency get frequency =>
      ReceivingFrequency.fromMinutes(syncIntervalMinutes);

  factory ReceivingPerformanceConfig.fromMap(Map<String, dynamic> map) {
    return ReceivingPerformanceConfig(
      speedMode: (map['speed_mode'] as String? ?? 'balanced').toLowerCase(),
      initialBatchSize:
          ((map['initial_batch_size'] as num?)?.toInt() ?? 400).clamp(50, 2000),
      backgroundBatchSize:
          ((map['background_batch_size'] as num?)?.toInt() ?? 150)
              .clamp(50, 2000),
      attachmentBatchSize:
          ((map['attachment_batch_size'] as num?)?.toInt() ?? 25).clamp(1, 200),
      maxConcurrency:
          ((map['max_concurrency'] as num?)?.toInt() ?? 2).clamp(1, 6),
      syncIntervalMinutes: ReceivingFrequency.fromMinutes(
        (map['sync_interval_minutes'] as num?)?.toInt() ?? 5,
      ).minutes,
      autoRetry: map['auto_retry'] as bool? ?? true,
      retryDelayMs:
          ((map['retry_delay_ms'] as num?)?.toInt() ?? 2000).clamp(250, 60000),
      exponentialBackoff: map['exponential_backoff'] as bool? ?? true,
      pauseSync: map['pause_sync'] as bool? ?? false,
      backgroundSyncEnabled: map['background_sync_enabled'] as bool? ?? true,
      attachmentPriority:
          (map['attachment_priority'] as String? ?? 'normal').toLowerCase(),
      fetchAttachmentsInline: map['fetch_attachments_inline'] as bool? ?? false,
      adaptiveBatching: map['adaptive_batching'] as bool? ?? false,
    );
  }

  Map<String, dynamic> toMap() => {
        'speed_mode': speedMode,
        'initial_batch_size': initialBatchSize.clamp(50, 2000),
        'background_batch_size': backgroundBatchSize.clamp(50, 2000),
        'attachment_batch_size': attachmentBatchSize.clamp(1, 200),
        'max_concurrency': maxConcurrency.clamp(1, 6),
        'sync_interval_minutes':
            ReceivingFrequency.fromMinutes(syncIntervalMinutes).minutes,
        'auto_retry': autoRetry,
        'retry_delay_ms': retryDelayMs.clamp(250, 60000),
        'exponential_backoff': exponentialBackoff,
        'pause_sync': pauseSync,
        'background_sync_enabled': backgroundSyncEnabled,
        'attachment_priority': attachmentPriority,
        'fetch_attachments_inline': fetchAttachmentsInline,
        'adaptive_batching': adaptiveBatching,
      };

  ReceivingPerformanceConfig copyWith({
    String? speedMode,
    int? initialBatchSize,
    int? backgroundBatchSize,
    int? attachmentBatchSize,
    int? maxConcurrency,
    int? syncIntervalMinutes,
    bool? autoRetry,
    int? retryDelayMs,
    bool? exponentialBackoff,
    bool? pauseSync,
    bool? backgroundSyncEnabled,
    String? attachmentPriority,
    bool? fetchAttachmentsInline,
    bool? adaptiveBatching,
  }) {
    return ReceivingPerformanceConfig(
      speedMode: speedMode ?? this.speedMode,
      initialBatchSize: initialBatchSize ?? this.initialBatchSize,
      backgroundBatchSize: backgroundBatchSize ?? this.backgroundBatchSize,
      attachmentBatchSize: attachmentBatchSize ?? this.attachmentBatchSize,
      maxConcurrency: maxConcurrency ?? this.maxConcurrency,
      syncIntervalMinutes: syncIntervalMinutes ?? this.syncIntervalMinutes,
      autoRetry: autoRetry ?? this.autoRetry,
      retryDelayMs: retryDelayMs ?? this.retryDelayMs,
      exponentialBackoff: exponentialBackoff ?? this.exponentialBackoff,
      pauseSync: pauseSync ?? this.pauseSync,
      backgroundSyncEnabled:
          backgroundSyncEnabled ?? this.backgroundSyncEnabled,
      attachmentPriority: attachmentPriority ?? this.attachmentPriority,
      fetchAttachmentsInline:
          fetchAttachmentsInline ?? this.fetchAttachmentsInline,
      adaptiveBatching: adaptiveBatching ?? this.adaptiveBatching,
    );
  }
}

class ReceivingConfigState {
  final ReceivingPerformanceConfig globalConfig;
  final Map<String, ReceivingPerformanceConfig> accountOverrides;
  final bool isLoaded;
  final bool isSaving;
  final String? lastError;

  const ReceivingConfigState({
    this.globalConfig = const ReceivingPerformanceConfig(),
    this.accountOverrides = const {},
    this.isLoaded = false,
    this.isSaving = false,
    this.lastError,
  });

  bool hasOverride(String accountId) =>
      accountId.isNotEmpty && accountOverrides.containsKey(accountId);

  ReceivingPerformanceConfig effectiveConfigFor(String? accountId) {
    if (accountId != null && accountId.isNotEmpty) {
      final over = accountOverrides[accountId];
      if (over != null) return over;
    }
    return globalConfig;
  }

  ReceivingFrequency effectiveFrequencyFor(String? accountId) =>
      effectiveConfigFor(accountId).frequency;

  ReceivingConfigState copyWith({
    ReceivingPerformanceConfig? globalConfig,
    Map<String, ReceivingPerformanceConfig>? accountOverrides,
    bool? isLoaded,
    bool? isSaving,
    String? Function()? lastError,
  }) {
    return ReceivingConfigState(
      globalConfig: globalConfig ?? this.globalConfig,
      accountOverrides: accountOverrides ?? this.accountOverrides,
      isLoaded: isLoaded ?? this.isLoaded,
      isSaving: isSaving ?? this.isSaving,
      lastError: lastError != null ? lastError() : this.lastError,
    );
  }
}

/// Single source of truth synchronizing General Settings, Account Settings,
/// Receiving & Sync Performance card, and background polling with Rust.
class ReceivingConfigNotifier extends Notifier<ReceivingConfigState> {
  MailRepository get _repo => ref.read(mailRepositoryProvider);

  @override
  ReceivingConfigState build() => const ReceivingConfigState();

  Future<ReceivingPerformanceConfig> loadGlobal() async {
    try {
      final res = await _repo.getSyncPerformanceConfig('');
      final raw = Map<String, dynamic>.from(
        (res['config'] as Map?) ?? const {},
      );
      final cfg = ReceivingPerformanceConfig.fromMap(raw);
      state = state.copyWith(
        globalConfig: cfg,
        isLoaded: true,
        lastError: () => null,
      );
      return cfg;
    } catch (e) {
      state = state.copyWith(lastError: () => e.toString());
      return state.globalConfig;
    }
  }

  Future<({ReceivingPerformanceConfig config, bool hasOverride})>
      loadAccount(String accountId) async {
    if (accountId.isEmpty) {
      final g = await loadGlobal();
      return (config: g, hasOverride: false);
    }
    final res = await _repo.getSyncPerformanceConfig(accountId);
    final raw = Map<String, dynamic>.from((res['config'] as Map?) ?? const {});
    final cfg = ReceivingPerformanceConfig.fromMap(raw);
    final hasOverride = res['has_override'] == true;
    final nextOverrides =
        Map<String, ReceivingPerformanceConfig>.from(state.accountOverrides);
    if (hasOverride) {
      nextOverrides[accountId] = cfg;
    } else {
      nextOverrides.remove(accountId);
    }
    state = state.copyWith(
      accountOverrides: nextOverrides,
      isLoaded: true,
      lastError: () => null,
    );
    return (config: cfg, hasOverride: hasOverride);
  }

  Future<void> loadAllAccounts(List<String> accountIds) async {
    await loadGlobal();
    for (final id in accountIds) {
      try {
        await loadAccount(id);
      } catch (_) {}
    }
  }

  Future<ReceivingPerformanceConfig> saveGlobal(
    ReceivingPerformanceConfig config,
  ) async {
    state = state.copyWith(isSaving: true, lastError: () => null);
    try {
      final res = await _repo.setSyncPerformanceConfig(
        accountId: null,
        config: config.toMap(),
      );
      final savedMap = Map<String, dynamic>.from(
        (res['config'] as Map?) ?? config.toMap(),
      );
      final saved = ReceivingPerformanceConfig.fromMap(savedMap);
      state = state.copyWith(
        globalConfig: saved,
        isLoaded: true,
        isSaving: false,
        lastError: () => null,
      );
      return saved;
    } catch (e) {
      state = state.copyWith(isSaving: false, lastError: () => e.toString());
      rethrow;
    }
  }

  Future<ReceivingPerformanceConfig> setGlobalFrequency(
    ReceivingFrequency frequency,
  ) async {
    return saveGlobal(
      state.globalConfig.copyWith(syncIntervalMinutes: frequency.minutes),
    );
  }

  Future<ReceivingPerformanceConfig> saveAccountOverride(
    String accountId,
    ReceivingPerformanceConfig config,
  ) async {
    state = state.copyWith(isSaving: true, lastError: () => null);
    try {
      final res = await _repo.setSyncPerformanceConfig(
        accountId: accountId,
        config: config.toMap(),
      );
      final savedMap = Map<String, dynamic>.from(
        (res['config'] as Map?) ?? config.toMap(),
      );
      final saved = ReceivingPerformanceConfig.fromMap(savedMap);
      final nextOverrides =
          Map<String, ReceivingPerformanceConfig>.from(state.accountOverrides);
      nextOverrides[accountId] = saved;
      state = state.copyWith(
        accountOverrides: nextOverrides,
        isLoaded: true,
        isSaving: false,
        lastError: () => null,
      );
      return saved;
    } catch (e) {
      state = state.copyWith(isSaving: false, lastError: () => e.toString());
      rethrow;
    }
  }

  Future<ReceivingPerformanceConfig> setAccountFrequencyOverride(
    String accountId,
    ReceivingFrequency? frequency,
  ) async {
    if (frequency == null) {
      return clearAccountOverride(accountId);
    }
    final base = state.effectiveConfigFor(accountId);
    return saveAccountOverride(
      accountId,
      base.copyWith(syncIntervalMinutes: frequency.minutes),
    );
  }

  Future<ReceivingPerformanceConfig> clearAccountOverride(
    String accountId,
  ) async {
    state = state.copyWith(isSaving: true, lastError: () => null);
    try {
      final res = await _repo.setSyncPerformanceConfig(
        accountId: accountId,
        config: null,
      );
      final savedMap = Map<String, dynamic>.from(
        (res['config'] as Map?) ?? state.globalConfig.toMap(),
      );
      final fallback = ReceivingPerformanceConfig.fromMap(savedMap);
      final nextOverrides =
          Map<String, ReceivingPerformanceConfig>.from(state.accountOverrides);
      nextOverrides.remove(accountId);
      state = state.copyWith(
        globalConfig: fallback,
        accountOverrides: nextOverrides,
        isSaving: false,
        lastError: () => null,
      );
      return fallback;
    } catch (e) {
      state = state.copyWith(isSaving: false, lastError: () => e.toString());
      rethrow;
    }
  }
}

final receivingConfigProvider =
    NotifierProvider<ReceivingConfigNotifier, ReceivingConfigState>(
  ReceivingConfigNotifier.new,
);
