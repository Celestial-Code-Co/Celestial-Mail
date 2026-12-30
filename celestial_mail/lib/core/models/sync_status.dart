enum SyncConnectionState {
  notConnected,
  connecting,
  synchronizing,
  upToDate,
  syncPaused,
  cancelled,
  offline,
  authenticationRequired,
  synchronizationFailed,
  partiallySynchronized,
}

extension SyncConnectionStateX on SyncConnectionState {
  static SyncConnectionState fromBackend(String raw) {
    switch (raw.toLowerCase()) {
      case 'connecting':
        return SyncConnectionState.connecting;
      case 'synchronizing':
        return SyncConnectionState.synchronizing;
      case 'up_to_date':
        return SyncConnectionState.upToDate;
      case 'sync_paused':
        return SyncConnectionState.syncPaused;
      case 'cancelled':
        return SyncConnectionState.cancelled;
      case 'offline':
        return SyncConnectionState.offline;
      case 'auth_required':
        return SyncConnectionState.authenticationRequired;
      case 'partial':
        return SyncConnectionState.partiallySynchronized;
      case 'failed':
        return SyncConnectionState.synchronizationFailed;
      case 'not_connected':
      default:
        return SyncConnectionState.notConnected;
    }
  }

  String get label {
    switch (this) {
      case SyncConnectionState.notConnected:
        return 'Not connected';
      case SyncConnectionState.connecting:
        return 'Connecting';
      case SyncConnectionState.synchronizing:
        return 'Synchronizing';
      case SyncConnectionState.upToDate:
        return 'Up to date';
      case SyncConnectionState.syncPaused:
        return 'Sync paused';
      case SyncConnectionState.cancelled:
        return 'Synchronization cancelled';
      case SyncConnectionState.offline:
        return 'Offline';
      case SyncConnectionState.authenticationRequired:
        return 'Authentication required';
      case SyncConnectionState.synchronizationFailed:
        return 'Synchronization failed';
      case SyncConnectionState.partiallySynchronized:
        return 'Partially synchronized';
    }
  }

  bool get isError =>
      this == SyncConnectionState.authenticationRequired ||
      this == SyncConnectionState.synchronizationFailed;

  bool get isActiveSync =>
      this == SyncConnectionState.connecting ||
      this == SyncConnectionState.synchronizing;
}

enum SyncPhase {
  idle,
  connecting,
  authenticating,
  discoveringMessages,
  downloadingMessages,
  processingAttachments,
  savingToDatabase,
  completed,
  cancelled,
  failed,
}

extension SyncPhaseX on SyncPhase {
  static SyncPhase fromBackend(String raw) {
    switch (raw.toLowerCase()) {
      case 'connecting':
        return SyncPhase.connecting;
      case 'authenticating':
        return SyncPhase.authenticating;
      case 'discovering_messages':
        return SyncPhase.discoveringMessages;
      case 'downloading_messages':
        return SyncPhase.downloadingMessages;
      case 'processing_attachments':
        return SyncPhase.processingAttachments;
      case 'saving_to_database':
        return SyncPhase.savingToDatabase;
      case 'completed':
        return SyncPhase.completed;
      case 'cancelled':
        return SyncPhase.cancelled;
      case 'failed':
        return SyncPhase.failed;
      case 'idle':
      default:
        return SyncPhase.idle;
    }
  }

  String get label {
    switch (this) {
      case SyncPhase.idle:
        return 'Idle';
      case SyncPhase.connecting:
        return 'Connecting';
      case SyncPhase.authenticating:
        return 'Authenticating';
      case SyncPhase.discoveringMessages:
        return 'Discovering messages';
      case SyncPhase.downloadingMessages:
        return 'Downloading messages';
      case SyncPhase.processingAttachments:
        return 'Processing attachments';
      case SyncPhase.savingToDatabase:
        return 'Saving to database';
      case SyncPhase.completed:
        return 'Synchronization completed';
      case SyncPhase.cancelled:
        return 'Synchronization cancelled';
      case SyncPhase.failed:
        return 'Synchronization failed';
    }
  }
}

class InternetSpeedProbeResult {
  final bool enabled;
  final bool isRunning;
  final String? endpoint;
  final double? downloadMbps;
  final double? uploadMbps;
  final int? latencyMs;
  final int bytesDownloaded;
  final int bytesUploaded;
  final DateTime? measuredAt;
  final String? error;

  const InternetSpeedProbeResult({
    this.enabled = false,
    this.isRunning = false,
    this.endpoint,
    this.downloadMbps,
    this.uploadMbps,
    this.latencyMs,
    this.bytesDownloaded = 0,
    this.bytesUploaded = 0,
    this.measuredAt,
    this.error,
  });

  factory InternetSpeedProbeResult.fromJson(Map<String, dynamic> map) {
    final ts = map['measured_at_ms'] as int? ?? 0;
    return InternetSpeedProbeResult(
      enabled: map['enabled'] as bool? ?? false,
      isRunning: map['is_running'] as bool? ?? false,
      endpoint: map['endpoint'] as String?,
      downloadMbps: (map['download_mbps'] as num?)?.toDouble(),
      uploadMbps: (map['upload_mbps'] as num?)?.toDouble(),
      latencyMs: map['latency_ms'] as int?,
      bytesDownloaded: map['bytes_downloaded'] as int? ?? 0,
      bytesUploaded: map['bytes_uploaded'] as int? ?? 0,
      measuredAt: ts > 0 ? DateTime.fromMillisecondsSinceEpoch(ts) : null,
      error: map['error'] as String?,
    );
  }
}

class SyncProgressSnapshot {
  final bool isSyncing;
  final String? accountId;
  final String? accountName;
  final String? protocol;
  final SyncPhase phase;
  final String connectionStatus;
  final String? currentFolder;
  final int messagesDiscovered;
  final int messagesDownloaded;
  final int messagesRemaining;
  final int failedMessages;
  final int retriedMessages;
  final int totalBytesDownloaded;
  final int? remainingBytes;
  final double currentBytesPerSec;
  final double averageBytesPerSec;
  final double mailDownloadMbps;
  final double messagesPerSecond;
  final int networkRequestDurationMs;
  final int elapsedMs;
  final int? estimatedRemainingMs;
  final int? mailLatencyMs;
  final InternetSpeedProbeResult? internetSpeedTest;
  final bool cancellationRequested;
  final String? errorMessage;
  final int downloadSpeedLimitBytesPerSec;
  final int? latestMessageTimestampMs;

  const SyncProgressSnapshot({
    this.isSyncing = false,
    this.accountId,
    this.accountName,
    this.protocol,
    this.phase = SyncPhase.idle,
    this.connectionStatus = 'Idle',
    this.currentFolder,
    this.messagesDiscovered = 0,
    this.messagesDownloaded = 0,
    this.messagesRemaining = 0,
    this.failedMessages = 0,
    this.retriedMessages = 0,
    this.totalBytesDownloaded = 0,
    this.remainingBytes,
    this.currentBytesPerSec = 0.0,
    this.averageBytesPerSec = 0.0,
    this.mailDownloadMbps = 0.0,
    this.messagesPerSecond = 0.0,
    this.networkRequestDurationMs = 0,
    this.elapsedMs = 0,
    this.estimatedRemainingMs,
    this.mailLatencyMs,
    this.internetSpeedTest,
    this.cancellationRequested = false,
    this.errorMessage,
    this.downloadSpeedLimitBytesPerSec = 0,
    this.latestMessageTimestampMs,
  });

  factory SyncProgressSnapshot.fromJson(Map<String, dynamic> map) {
    final probeMap = map['internet_speed_test'] as Map<String, dynamic>?;
    return SyncProgressSnapshot(
      isSyncing: map['is_syncing'] as bool? ?? false,
      accountId: map['account_id'] as String?,
      accountName: map['account_name'] as String?,
      protocol: map['protocol'] as String?,
      phase: SyncPhaseX.fromBackend(map['phase'] as String? ?? 'idle'),
      connectionStatus: map['connection_status'] as String? ?? 'Idle',
      currentFolder: map['current_folder'] as String?,
      messagesDiscovered: map['messages_discovered'] as int? ?? 0,
      messagesDownloaded: map['messages_downloaded'] as int? ?? 0,
      messagesRemaining: map['messages_remaining'] as int? ?? 0,
      failedMessages: map['failed_messages'] as int? ?? 0,
      retriedMessages: map['retried_messages'] as int? ?? 0,
      totalBytesDownloaded: map['total_bytes_downloaded'] as int? ?? 0,
      remainingBytes: map['remaining_bytes'] as int?,
      currentBytesPerSec: (map['current_bytes_per_sec'] as num?)?.toDouble() ?? 0.0,
      averageBytesPerSec: (map['average_bytes_per_sec'] as num?)?.toDouble() ?? 0.0,
      mailDownloadMbps: (map['mail_download_mbps'] as num?)?.toDouble() ?? 0.0,
      messagesPerSecond: (map['messages_per_second'] as num?)?.toDouble() ?? 0.0,
      networkRequestDurationMs: map['network_request_duration_ms'] as int? ?? 0,
      elapsedMs: map['elapsed_ms'] as int? ?? 0,
      estimatedRemainingMs: map['estimated_remaining_ms'] as int?,
      mailLatencyMs: map['mail_latency_ms'] as int?,
      internetSpeedTest:
          probeMap != null ? InternetSpeedProbeResult.fromJson(probeMap) : null,
      cancellationRequested: map['cancellation_requested'] as bool? ?? false,
      errorMessage: map['error_message'] as String?,
      downloadSpeedLimitBytesPerSec: map['download_speed_limit_bytes_per_sec'] as int? ?? 0,
      latestMessageTimestampMs: map['latest_message_timestamp_ms'] as int?,
    );
  }

  double? get progressFraction {
    if (messagesDiscovered <= 0) return null;
    return (messagesDownloaded / messagesDiscovered).clamp(0.0, 1.0);
  }

  static String formatThroughput(double bytesPerSec) {
    if (bytesPerSec <= 0 || !bytesPerSec.isFinite) return '0 KB/s';
    final kb = bytesPerSec / 1024.0;
    if (kb < 1024.0) {
      return '${kb.toStringAsFixed(kb >= 100 ? 0 : 1)} KB/s';
    }
    final mb = kb / 1024.0;
    return '${mb.toStringAsFixed(1)} MB/s';
  }

  static String formatBytes(int bytes) {
    if (bytes <= 0) return '0 B';
    if (bytes < 1024) return '$bytes B';
    final kb = bytes / 1024.0;
    if (kb < 1024.0) return '${kb.toStringAsFixed(1)} KB';
    final mb = kb / 1024.0;
    if (mb < 1024.0) return '${mb.toStringAsFixed(1)} MB';
    final gb = mb / 1024.0;
    return '${gb.toStringAsFixed(2)} GB';
  }

  static String formatDurationClock(int ms) {
    final totalSecs = (ms / 1000).floor().clamp(0, 86400 * 99);
    final hours = totalSecs ~/ 3600;
    final mins = (totalSecs % 3600) ~/ 60;
    final secs = totalSecs % 60;
    String pad(int n) => n.toString().padLeft(2, '0');
    if (hours > 0) {
      return '${pad(hours)}:${pad(mins)}:${pad(secs)}';
    }
    return '${pad(mins)}:${pad(secs)}';
  }

  static String formatMbps(double? mbps) {
    if (mbps == null || !mbps.isFinite) return 'Not measurable';
    if (mbps <= 0) return '0.00 Mbps';
    if (mbps >= 100) return '${mbps.toStringAsFixed(0)} Mbps';
    if (mbps >= 10) return '${mbps.toStringAsFixed(1)} Mbps';
    return '${mbps.toStringAsFixed(2)} Mbps';
  }
}

class AccountSyncResult {
  final String accountId;
  final SyncConnectionState state;
  final String message;
  final int messagesRetrieved;
  final int messagesUpdated;
  final List<String> errors;
  final DateTime? timestamp;
  final int totalBytesDownloaded;
  final int elapsedMs;
  final double averageBytesPerSec;

  const AccountSyncResult({
    required this.accountId,
    required this.state,
    required this.message,
    this.messagesRetrieved = 0,
    this.messagesUpdated = 0,
    this.errors = const [],
    this.timestamp,
    this.totalBytesDownloaded = 0,
    this.elapsedMs = 0,
    this.averageBytesPerSec = 0.0,
  });

  factory AccountSyncResult.fromJson(Map<String, dynamic> map) {
    final ts = map['timestamp_ms'] as int? ?? 0;
    return AccountSyncResult(
      accountId: map['account_id'] as String? ?? '',
      state: SyncConnectionStateX.fromBackend(map['status'] as String? ?? 'failed'),
      message: map['message'] as String? ?? '',
      messagesRetrieved: map['messages_retrieved'] as int? ?? 0,
      messagesUpdated: map['messages_updated'] as int? ?? 0,
      errors: (map['errors'] as List<dynamic>?)?.map((e) => e.toString()).toList() ?? const [],
      timestamp: ts > 0 ? DateTime.fromMillisecondsSinceEpoch(ts) : null,
      totalBytesDownloaded: map['total_bytes_downloaded'] as int? ?? 0,
      elapsedMs: map['elapsed_ms'] as int? ?? 0,
      averageBytesPerSec: (map['average_bytes_per_sec'] as num?)?.toDouble() ?? 0.0,
    );
  }
}

class SyncDiagnosticRecord {
  final int id;
  final String accountId;
  final String accountName;
  final String accountEmail;
  final DateTime startedAt;
  final DateTime completedAt;
  final String status;
  final int messagesDiscovered;
  final int messagesDownloaded;
  final int messagesSkipped;
  final int messagesFailed;
  final String? failedOperation;
  final List<String> errors;

  const SyncDiagnosticRecord({
    required this.id,
    required this.accountId,
    required this.accountName,
    required this.accountEmail,
    required this.startedAt,
    required this.completedAt,
    required this.status,
    required this.messagesDiscovered,
    required this.messagesDownloaded,
    required this.messagesSkipped,
    required this.messagesFailed,
    this.failedOperation,
    this.errors = const [],
  });

  factory SyncDiagnosticRecord.fromJson(Map<String, dynamic> map) {
    return SyncDiagnosticRecord(
      id: map['id'] as int? ?? 0,
      accountId: map['account_id'] as String? ?? '',
      accountName: map['account_name'] as String? ?? '',
      accountEmail: map['account_email'] as String? ?? '',
      startedAt: DateTime.fromMillisecondsSinceEpoch(map['started_at_ms'] as int),
      completedAt: DateTime.fromMillisecondsSinceEpoch(map['completed_at_ms'] as int),
      status: map['status'] as String? ?? 'failed',
      messagesDiscovered: map['messages_discovered'] as int? ?? 0,
      messagesDownloaded: map['messages_downloaded'] as int? ?? 0,
      messagesSkipped: map['messages_skipped'] as int? ?? 0,
      messagesFailed: map['messages_failed'] as int? ?? 0,
      failedOperation: map['failed_operation'] as String?,
      errors: (map['errors'] as List<dynamic>?)?.map((error) => error.toString()).toList() ?? const [],
    );
  }
}

class ConnectionTestSideStatus {
  final bool ok;
  final String protocol;
  final String host;
  final int port;
  final String security;
  final String? errorKind;
  final String? error;
  final String summary;

  const ConnectionTestSideStatus({
    required this.ok,
    required this.protocol,
    required this.host,
    required this.port,
    required this.security,
    this.errorKind,
    this.error,
    required this.summary,
  });

  factory ConnectionTestSideStatus.fromJson(Map<String, dynamic> map) {
    return ConnectionTestSideStatus(
      ok: map['ok'] as bool? ?? false,
      protocol: map['protocol'] as String? ?? '',
      host: map['host'] as String? ?? '',
      port: (map['port'] as num?)?.toInt() ?? 0,
      security: map['security'] as String? ?? '',
      errorKind: map['error_kind'] as String?,
      error: map['error'] as String?,
      summary: map['summary'] as String? ?? '',
    );
  }
}

class DetailedConnectionTestResult {
  final bool overallOk;
  final String summary;
  final ConnectionTestSideStatus incoming;
  final ConnectionTestSideStatus outgoing;

  const DetailedConnectionTestResult({
    required this.overallOk,
    required this.summary,
    required this.incoming,
    required this.outgoing,
  });

  factory DetailedConnectionTestResult.fromJson(Map<String, dynamic> map) {
    return DetailedConnectionTestResult(
      overallOk: map['overall_ok'] as bool? ?? false,
      summary: map['summary'] as String? ?? '',
      incoming: ConnectionTestSideStatus.fromJson(
        Map<String, dynamic>.from(map['incoming'] as Map? ?? const {}),
      ),
      outgoing: ConnectionTestSideStatus.fromJson(
        Map<String, dynamic>.from(map['outgoing'] as Map? ?? const {}),
      ),
    );
  }
}

class MailboxCounts {
  final int unifiedInboxTotal;
  final int unifiedInboxUnread;
  final int allMailTotal;
  final int allMailUnread;
  final int unreadTotal;
  final int starredTotal;
  final int starredUnread;
  final int importantTotal;
  final int importantUnread;
  final int sentTotal;
  final int draftsTotal;
  final int archiveTotal;
  final int archiveUnread;
  final int scheduledTotal;
  final int trashTotal;
  final int spamTotal;
  final int spamUnread;
  final Map<String, ({int total, int unread})> accountCounts;

  const MailboxCounts({
    this.unifiedInboxTotal = 0,
    this.unifiedInboxUnread = 0,
    this.allMailTotal = 0,
    this.allMailUnread = 0,
    this.unreadTotal = 0,
    this.starredTotal = 0,
    this.starredUnread = 0,
    this.importantTotal = 0,
    this.importantUnread = 0,
    this.sentTotal = 0,
    this.draftsTotal = 0,
    this.archiveTotal = 0,
    this.archiveUnread = 0,
    this.scheduledTotal = 0,
    this.trashTotal = 0,
    this.spamTotal = 0,
    this.spamUnread = 0,
    this.accountCounts = const {},
  });

  factory MailboxCounts.fromJson(Map<String, dynamic> map) {
    final accMap = <String, ({int total, int unread})>{};
    final accList = map['account_counts'] as List<dynamic>? ?? [];
    for (final item in accList) {
      final m = item as Map<String, dynamic>;
      final id = m['account_id'] as String? ?? '';
      if (id.isNotEmpty) {
        accMap[id] = (
          total: m['total_count'] as int? ?? 0,
          unread: m['unread_count'] as int? ?? 0,
        );
      }
    }

    return MailboxCounts(
      unifiedInboxTotal: map['unified_inbox_total'] as int? ?? 0,
      unifiedInboxUnread: map['unified_inbox_unread'] as int? ?? 0,
      allMailTotal: map['all_mail_total'] as int? ?? 0,
      allMailUnread: map['all_mail_unread'] as int? ?? 0,
      unreadTotal: map['unread_total'] as int? ?? 0,
      starredTotal: map['starred_total'] as int? ?? 0,
      starredUnread: map['starred_unread'] as int? ?? 0,
      importantTotal: map['important_total'] as int? ?? 0,
      importantUnread: map['important_unread'] as int? ?? 0,
      sentTotal: map['sent_total'] as int? ?? 0,
      draftsTotal: map['drafts_total'] as int? ?? 0,
      archiveTotal: map['archive_total'] as int? ?? 0,
      archiveUnread: map['archive_unread'] as int? ?? 0,
      scheduledTotal: map['scheduled_total'] as int? ?? 0,
      trashTotal: map['trash_total'] as int? ?? 0,
      spamTotal: map['spam_total'] as int? ?? 0,
      spamUnread: map['spam_unread'] as int? ?? 0,
      accountCounts: accMap,
    );
  }
}
