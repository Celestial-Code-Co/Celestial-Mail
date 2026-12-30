import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/models/email_account.dart';
import '../../core/models/email_folder.dart';
import '../../core/models/email_tag.dart';
import '../../core/models/email_message.dart';
import '../../core/models/receiving_config.dart';
import '../../core/models/sync_status.dart';
import '../../core/notifications/notification_service.dart';
import '../../core/repositories/mail_repository.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/rules/mail_rule.dart';

export '../../core/repositories/mail_repository.dart'
    show mailRepositoryProvider;

const List<String> builtInInboxCategories = [
  'primary',
  'promotions',
  'social',
  'purchases',
  'updates',
  'finance',
  'travel',
];

String formatCategoryLabel(String category) {
  final trimmed = category.trim();
  if (trimmed.isEmpty) return 'Primary';
  return trimmed
      .split(RegExp(r'[_\s-]+'))
      .where((w) => w.isNotEmpty)
      .map((w) => '${w[0].toUpperCase()}${w.substring(1).toLowerCase()}')
      .join(' ');
}

enum MessageFilter { all, unread }

enum MessageSort { newest, oldest, sender, subject }

class SendCancelledException implements Exception {
  const SendCancelledException();

  @override
  String toString() => 'Send cancelled';
}

class ComposeDraftPrefill {
  final String? draftId;
  final String? accountId;
  final String to;
  final String cc;
  final String subject;
  final String bodyText;

  const ComposeDraftPrefill({
    this.draftId,
    this.accountId,
    this.to = '',
    this.cc = '',
    this.subject = '',
    this.bodyText = '',
  });
}

final Expando<List<EmailMessage>> _filteredMessagesCache =
    Expando<List<EmailMessage>>('filteredMessages');

bool _sameProgressSnapshot(SyncProgressSnapshot a, SyncProgressSnapshot b) {
  return a.isSyncing == b.isSyncing &&
      a.phase == b.phase &&
      a.messagesDownloaded == b.messagesDownloaded &&
      a.messagesDiscovered == b.messagesDiscovered &&
      a.cancellationRequested == b.cancellationRequested &&
      a.errorMessage == b.errorMessage &&
      a.accountId == b.accountId &&
      (a.currentBytesPerSec ~/ 1024) == (b.currentBytesPerSec ~/ 1024) &&
      (a.totalBytesDownloaded ~/ 4096) == (b.totalBytesDownloaded ~/ 4096);
}

class MailState {
  final bool isInitialLoadDone;
  final bool isStartupInitializing;
  final String? startupStage;
  final String? startupError;
  final EmailAccount activeAccount;
  final List<EmailAccount> accounts;
  final List<EmailFolder> unifiedFolders;
  final List<EmailFolder> customFolders;
  final List<EmailTag> tags;
  final List<EmailMessage> messages;
  final MailboxCounts mailboxCounts;
  final String selectedFolderId;
  final String? selectedTagId;
  final String? selectedAccountId;
  final EmailMessage? selectedMessage;
  final Set<String> multiSelectedIds;
  final String searchQuery;
  final bool isSearchResultsActive;
  final MessageFilter filter;
  final MessageSort sort;
  final String inboxType;
  final bool isSyncing;
  final SyncConnectionState syncConnectionState;
  final String syncStatus;
  final String? currentSyncAccountName;
  final int syncRetrievedCount;
  final int syncUpdatedCount;
  final List<String> syncErrors;
  final DateTime? lastSyncTime;
  final SyncProgressSnapshot syncProgress;
  final InternetSpeedProbeResult? internetSpeedProbe;
  final bool isSyncMonitorExpanded;
  final bool speedTestEnabled;
  final String speedTestDownloadUrl;
  final String speedTestUploadUrl;
  final bool isMeasuringSpeed;
  final bool isComposeOpen;
  final ComposeDraftPrefill? composePrefill;
  final bool isAdvancedSearchOpen;
  final bool isReadingPaneVisible;
  final String readingPaneLayout;
  final bool isFocusedReadingOpen;
  final int previewMaxLines;
  final String defaultReplyBehavior;
  final int undoSendSeconds;
  final bool notifySyncErrors;
  final bool blockRemoteImages;
  final bool blockTracking;
  final bool loadExternalImages;
  final bool autoSyncEnabled;
  final String syncIntervalSetting;
  final bool isSyncPaused;
  final bool hasMoreMessages;
  final String selectedCategory;
  final List<String> customCategories;
  final bool groupByThread;
  final String inboxDensity;
  final String? loadingMessageBodyId;
  final String? messageBodyError;

  List<String> get availableCategories {
    final seen = <String>{...builtInInboxCategories};
    final out = <String>[...builtInInboxCategories];
    void addIfCustom(String raw) {
      final norm = raw.trim().toLowerCase();
      if (norm.isNotEmpty && norm != 'all' && seen.add(norm)) {
        out.add(norm);
      }
    }

    for (final c in customCategories) {
      addIfCustom(c);
    }
    for (final m in messages) {
      addIfCustom(m.category);
    }
    return out;
  }

  const MailState({
    this.isInitialLoadDone = false,
    this.isStartupInitializing = true,
    this.startupStage,
    this.startupError,
    required this.activeAccount,
    required this.accounts,
    required this.unifiedFolders,
    required this.customFolders,
    required this.tags,
    required this.messages,
    this.mailboxCounts = const MailboxCounts(),
    required this.selectedFolderId,
    this.selectedTagId,
    this.selectedAccountId,
    this.selectedMessage,
    this.multiSelectedIds = const {},
    this.searchQuery = '',
    this.isSearchResultsActive = false,
    this.filter = MessageFilter.all,
    this.sort = MessageSort.newest,
    this.inboxType = 'Default',
    this.isSyncing = false,
    this.syncConnectionState = SyncConnectionState.notConnected,
    this.syncStatus = 'Not connected',
    this.currentSyncAccountName,
    this.syncRetrievedCount = 0,
    this.syncUpdatedCount = 0,
    this.syncErrors = const [],
    this.lastSyncTime,
    this.syncProgress = const SyncProgressSnapshot(),
    this.internetSpeedProbe,
    this.isSyncMonitorExpanded = false,
    this.speedTestEnabled = false,
    this.speedTestDownloadUrl = '',
    this.speedTestUploadUrl = '',
    this.isMeasuringSpeed = false,
    this.isComposeOpen = false,
    this.composePrefill,
    this.isAdvancedSearchOpen = false,
    this.isReadingPaneVisible = true,
    this.readingPaneLayout = 'Right',
    this.isFocusedReadingOpen = false,
    this.previewMaxLines = 2,
    this.defaultReplyBehavior = 'Reply',
    this.undoSendSeconds = 10,
    this.notifySyncErrors = true,
    this.blockRemoteImages = true,
    this.blockTracking = true,
    this.loadExternalImages = false,
    this.autoSyncEnabled = true,
    this.syncIntervalSetting = 'Every 5 minutes',
    this.isSyncPaused = false,
    this.hasMoreMessages = false,
    this.selectedCategory = 'all',
    this.customCategories = const [],
    this.groupByThread = false,
    this.inboxDensity = 'Default',
    this.loadingMessageBodyId,
    this.messageBodyError,
  });

  MailState copyWith({
    bool? isInitialLoadDone,
    bool? isStartupInitializing,
    String? Function()? startupStage,
    String? Function()? startupError,
    EmailAccount? activeAccount,
    List<EmailAccount>? accounts,
    List<EmailFolder>? unifiedFolders,
    List<EmailFolder>? customFolders,
    List<EmailTag>? tags,
    List<EmailMessage>? messages,
    MailboxCounts? mailboxCounts,
    String? selectedFolderId,
    String? Function()? selectedTagId,
    String? Function()? selectedAccountId,
    EmailMessage? Function()? selectedMessage,
    Set<String>? multiSelectedIds,
    String? searchQuery,
    bool? isSearchResultsActive,
    MessageFilter? filter,
    MessageSort? sort,
    String? inboxType,
    bool? isSyncing,
    SyncConnectionState? syncConnectionState,
    String? syncStatus,
    String? Function()? currentSyncAccountName,
    int? syncRetrievedCount,
    int? syncUpdatedCount,
    List<String>? syncErrors,
    DateTime? Function()? lastSyncTime,
    SyncProgressSnapshot? syncProgress,
    InternetSpeedProbeResult? Function()? internetSpeedProbe,
    bool? isSyncMonitorExpanded,
    bool? speedTestEnabled,
    String? speedTestDownloadUrl,
    String? speedTestUploadUrl,
    bool? isMeasuringSpeed,
    bool? isComposeOpen,
    ComposeDraftPrefill? Function()? composePrefill,
    bool? isAdvancedSearchOpen,
    bool? isReadingPaneVisible,
    String? readingPaneLayout,
    bool? isFocusedReadingOpen,
    int? previewMaxLines,
    String? defaultReplyBehavior,
    int? undoSendSeconds,
    bool? notifySyncErrors,
    bool? blockRemoteImages,
    bool? blockTracking,
    bool? loadExternalImages,
    bool? autoSyncEnabled,
    String? syncIntervalSetting,
    bool? isSyncPaused,
    bool? hasMoreMessages,
    String? selectedCategory,
    List<String>? customCategories,
    bool? groupByThread,
    String? inboxDensity,
    String? Function()? loadingMessageBodyId,
    String? Function()? messageBodyError,
  }) {
    return MailState(
      isInitialLoadDone: isInitialLoadDone ?? this.isInitialLoadDone,
      isStartupInitializing:
          isStartupInitializing ?? this.isStartupInitializing,
      startupStage: startupStage != null ? startupStage() : this.startupStage,
      startupError: startupError != null ? startupError() : this.startupError,
      activeAccount: activeAccount ?? this.activeAccount,
      accounts: accounts ?? this.accounts,
      unifiedFolders: unifiedFolders ?? this.unifiedFolders,
      customFolders: customFolders ?? this.customFolders,
      tags: tags ?? this.tags,
      messages: messages ?? this.messages,
      mailboxCounts: mailboxCounts ?? this.mailboxCounts,
      selectedFolderId: selectedFolderId ?? this.selectedFolderId,
      selectedTagId: selectedTagId != null
          ? selectedTagId()
          : this.selectedTagId,
      selectedAccountId: selectedAccountId != null
          ? selectedAccountId()
          : this.selectedAccountId,
      selectedMessage: selectedMessage != null
          ? selectedMessage()
          : this.selectedMessage,
      multiSelectedIds: multiSelectedIds ?? this.multiSelectedIds,
      searchQuery: searchQuery ?? this.searchQuery,
      isSearchResultsActive:
          isSearchResultsActive ?? this.isSearchResultsActive,
      filter: filter ?? this.filter,
      sort: sort ?? this.sort,
      inboxType: inboxType ?? this.inboxType,
      isSyncing: isSyncing ?? this.isSyncing,
      syncConnectionState: syncConnectionState ?? this.syncConnectionState,
      syncStatus: syncStatus ?? this.syncStatus,
      currentSyncAccountName: currentSyncAccountName != null
          ? currentSyncAccountName()
          : this.currentSyncAccountName,
      syncRetrievedCount: syncRetrievedCount ?? this.syncRetrievedCount,
      syncUpdatedCount: syncUpdatedCount ?? this.syncUpdatedCount,
      syncErrors: syncErrors ?? this.syncErrors,
      lastSyncTime: lastSyncTime != null ? lastSyncTime() : this.lastSyncTime,
      syncProgress: syncProgress ?? this.syncProgress,
      internetSpeedProbe: internetSpeedProbe != null
          ? internetSpeedProbe()
          : this.internetSpeedProbe,
      isSyncMonitorExpanded:
          isSyncMonitorExpanded ?? this.isSyncMonitorExpanded,
      speedTestEnabled: speedTestEnabled ?? this.speedTestEnabled,
      speedTestDownloadUrl: speedTestDownloadUrl ?? this.speedTestDownloadUrl,
      speedTestUploadUrl: speedTestUploadUrl ?? this.speedTestUploadUrl,
      isMeasuringSpeed: isMeasuringSpeed ?? this.isMeasuringSpeed,
      isComposeOpen: isComposeOpen ?? this.isComposeOpen,
      composePrefill: composePrefill != null
          ? composePrefill()
          : this.composePrefill,
      isAdvancedSearchOpen: isAdvancedSearchOpen ?? this.isAdvancedSearchOpen,
      isReadingPaneVisible: isReadingPaneVisible ?? this.isReadingPaneVisible,
      readingPaneLayout: readingPaneLayout ?? this.readingPaneLayout,
      isFocusedReadingOpen: isFocusedReadingOpen ?? this.isFocusedReadingOpen,
      previewMaxLines: previewMaxLines ?? this.previewMaxLines,
      defaultReplyBehavior: defaultReplyBehavior ?? this.defaultReplyBehavior,
      undoSendSeconds: undoSendSeconds ?? this.undoSendSeconds,
      notifySyncErrors: notifySyncErrors ?? this.notifySyncErrors,
      blockRemoteImages: blockRemoteImages ?? this.blockRemoteImages,
      blockTracking: blockTracking ?? this.blockTracking,
      loadExternalImages: loadExternalImages ?? this.loadExternalImages,
      autoSyncEnabled: autoSyncEnabled ?? this.autoSyncEnabled,
      syncIntervalSetting: syncIntervalSetting ?? this.syncIntervalSetting,
      isSyncPaused: isSyncPaused ?? this.isSyncPaused,
      hasMoreMessages: hasMoreMessages ?? this.hasMoreMessages,
      selectedCategory: selectedCategory ?? this.selectedCategory,
      customCategories: customCategories ?? this.customCategories,
      groupByThread: groupByThread ?? this.groupByThread,
      inboxDensity: inboxDensity ?? this.inboxDensity,
      loadingMessageBodyId: loadingMessageBodyId != null
          ? loadingMessageBodyId()
          : this.loadingMessageBodyId,
      messageBodyError: messageBodyError != null
          ? messageBodyError()
          : this.messageBodyError,
    );
  }

  /// Filtered and sorted messages for display in the middle panel (cached per immutable MailState).
  List<EmailMessage> get filteredMessages {
    final cached = _filteredMessagesCache[this];
    if (cached != null) return cached;
    final computed = messages.where((msg) {
      if (isSearchResultsActive) {
        if (filter == MessageFilter.unread && msg.isRead) return false;
        return true;
      }

      if (selectedAccountId != null && msg.accountId != selectedAccountId) {
        return false;
      }

      if (selectedTagId != null) {
        if (!msg.tagIds.contains(selectedTagId)) return false;
      } else {
        final fid = selectedFolderId.toLowerCase();
        final mfid = msg.folderId.toLowerCase();

        if (fid == 'uf_inbox') {
          if (!mfid.contains('inbox') && mfid != 'uf_inbox') return false;
        } else if (fid == 'uf_sent') {
          if (!mfid.contains('sent') && mfid != 'uf_sent') return false;
        } else if (fid == 'uf_drafts') {
          if (!mfid.contains('draft') && !msg.isDraft && mfid != 'uf_drafts') {
            return false;
          }
        } else if (fid == 'uf_trash') {
          if (!mfid.contains('trash') &&
              !mfid.contains('bin') &&
              mfid != 'uf_trash') {
            return false;
          }
        } else if (fid == 'uf_spam') {
          if (!mfid.contains('spam') &&
              !mfid.contains('junk') &&
              mfid != 'uf_spam') {
            return false;
          }
        } else if (fid == 'uf_archive') {
          if (!mfid.contains('archive') && mfid != 'uf_archive') return false;
        } else if (fid == 'uf_all') {
          if (mfid.contains('trash') ||
              mfid.contains('spam') ||
              mfid.contains('junk')) {
            return false;
          }
        } else if (fid == 'uf_unread') {
          if (msg.isRead || mfid.contains('trash') || mfid.contains('spam')) {
            return false;
          }
        } else if (fid == 'uf_starred') {
          if (!msg.isStarred) return false;
        } else if (fid == 'uf_important') {
          if (!msg.isImportant) return false;
        } else if (fid == 'uf_scheduled') {
          if (!mfid.contains('scheduled')) return false;
        } else if (fid == 'uf_snoozed') {
          if (!msg.isSnoozed) return false;
        } else {
          if (mfid != fid) return false;
        }
      }

      if (selectedFolderId.toLowerCase() != 'uf_snoozed' && msg.isSnoozed) {
        return false;
      }

      if (selectedCategory != 'all' &&
          msg.category.toLowerCase() != selectedCategory.toLowerCase()) {
        return false;
      }

      if (filter == MessageFilter.unread && msg.isRead) {
        return false;
      }

      if (searchQuery.trim().isNotEmpty) {
        final q = searchQuery.toLowerCase();
        final matchSubject = msg.subject.toLowerCase().contains(q);
        final matchSender =
            msg.senderName.toLowerCase().contains(q) ||
            msg.senderAddress.toLowerCase().contains(q);
        final matchSnippet = msg.snippet.toLowerCase().contains(q);
        final matchBody = msg.bodyText.toLowerCase().contains(q);
        if (!matchSubject && !matchSender && !matchSnippet && !matchBody) {
          return false;
        }
      }

      return true;
    }).toList()..sort((a, b) {
      if (a.isPinned != b.isPinned) {
        return a.isPinned ? -1 : 1;
      }
      if (inboxType == 'Unread first' && a.isRead != b.isRead) {
        return a.isRead ? 1 : -1;
      }
      if (inboxType == 'Starred first' && a.isStarred != b.isStarred) {
        return a.isStarred ? -1 : 1;
      }
      switch (sort) {
        case MessageSort.newest:
          return b.timestamp.compareTo(a.timestamp);
        case MessageSort.oldest:
          return a.timestamp.compareTo(b.timestamp);
        case MessageSort.sender:
          return a.senderName.toLowerCase().compareTo(
            b.senderName.toLowerCase(),
          );
        case MessageSort.subject:
          return a.subject.toLowerCase().compareTo(b.subject.toLowerCase());
      }
    });
    _filteredMessagesCache[this] = computed;
    return computed;
  }

  EmailFolder? get currentFolderObject {
    if (selectedAccountId != null) {
      final acc = accounts.where((a) => a.id == selectedAccountId).firstOrNull;
      if (acc != null) {
        final match = acc.folders
            .where((f) => f.id == selectedFolderId)
            .firstOrNull;
        if (match != null) return match;
      }
    }
    final unified = unifiedFolders
        .where((f) => f.id == selectedFolderId)
        .firstOrNull;
    if (unified != null) return unified;
    return customFolders.where((f) => f.id == selectedFolderId).firstOrNull;
  }

  String get currentHeading {
    if (isSearchResultsActive) {
      return 'Search results';
    }
    if (selectedTagId != null) {
      final tag = tags.where((t) => t.id == selectedTagId).firstOrNull;
      return tag != null ? 'Tag: ${tag.name}' : 'Tag';
    }
    if (selectedAccountId != null) {
      final acc = accounts.where((a) => a.id == selectedAccountId).firstOrNull;
      final folder = currentFolderObject;
      if (acc != null && folder != null) {
        return '${acc.displayName} · ${folder.name}';
      }
    }
    return currentFolderObject?.name ?? 'Messages';
  }

  int get currentFolderTotalCount {
    if (isSearchResultsActive ||
        selectedTagId != null ||
        searchQuery.trim().isNotEmpty ||
        selectedCategory != 'all' ||
        filter == MessageFilter.unread) {
      return filteredMessages.length;
    }
    if (selectedAccountId != null && selectedFolderId.startsWith('uf_')) {
      return filteredMessages.length;
    }
    return currentFolderObject?.totalCount ?? filteredMessages.length;
  }

  int get currentFolderUnreadCount {
    if (isSearchResultsActive ||
        selectedTagId != null ||
        searchQuery.trim().isNotEmpty ||
        selectedCategory != 'all' ||
        filter == MessageFilter.unread) {
      return filteredMessages.where((m) => !m.isRead).length;
    }
    if (selectedAccountId != null && selectedFolderId.startsWith('uf_')) {
      return filteredMessages.where((m) => !m.isRead).length;
    }
    return currentFolderObject?.unreadCount ??
        filteredMessages.where((m) => !m.isRead).length;
  }
}

class MailNotifier extends Notifier<MailState> {
  Completer<void>? _pendingSendCancellation;

  final Set<String> _activeSyncAccountIds = {};
  final Set<String> _fetchingBodyIds = {};
  final Map<String, DateTime> _lastAutoPollAt = {};
  Timer? _autoSyncTimer;
  Timer? _progressPollTimer;
  Timer? _idlePollTimer;
  Timer? _startupDeferredTimer;
  bool _isIncrementalRefreshing = false;
  int _lastIncrementalRefreshDownloaded = 0;
  DateTime _lastIncrementalRefreshAt = DateTime.fromMillisecondsSinceEpoch(0);

  MailRepository get _repo => ref.read(mailRepositoryProvider);

  static List<EmailFolder> _applyCountsToUnifiedFolders(MailboxCounts counts) {
    return [
      EmailFolder(
        id: 'uf_inbox',
        name: 'Inbox',
        type: FolderType.inbox,
        unreadCount: counts.unifiedInboxUnread,
        totalCount: counts.unifiedInboxTotal,
      ),
      EmailFolder(
        id: 'uf_starred',
        name: 'Starred',
        type: FolderType.starred,
        unreadCount: counts.starredUnread,
        totalCount: counts.starredTotal,
      ),
      EmailFolder(
        id: 'uf_sent',
        name: 'Sent',
        type: FolderType.sent,
        totalCount: counts.sentTotal,
      ),
      EmailFolder(
        id: 'uf_drafts',
        name: 'Drafts',
        type: FolderType.drafts,
        totalCount: counts.draftsTotal,
      ),
      EmailFolder(
        id: 'uf_archive',
        name: 'Archive',
        type: FolderType.archive,
        unreadCount: counts.archiveUnread,
        totalCount: counts.archiveTotal,
      ),
      EmailFolder(
        id: 'uf_trash',
        name: 'Trash',
        type: FolderType.trash,
        totalCount: counts.trashTotal,
      ),
    ];
  }

  static String _formatSyncTime(DateTime? dt) {
    if (dt == null) return 'never';
    final diff = DateTime.now().difference(dt);
    if (diff.inSeconds < 60) return 'just now';
    if (diff.inMinutes < 60) return '${diff.inMinutes}m ago';
    return DateFormat('h:mm a').format(dt);
  }

  static (SyncConnectionState, String, DateTime?) _deriveAggregateStatus(
    List<EmailAccount> accounts,
  ) {
    if (accounts.isEmpty) {
      return (
        SyncConnectionState.notConnected,
        'Not connected · No accounts configured',
        null,
      );
    }

    final enabled = accounts.where((a) => a.isActive).toList();
    if (enabled.isEmpty) {
      return (SyncConnectionState.syncPaused, 'Sync paused', null);
    }

    if (enabled.any(
      (a) =>
          !a.hasCredentials ||
          a.syncState == SyncConnectionState.authenticationRequired,
    )) {
      return (
        SyncConnectionState.authenticationRequired,
        'Authentication required',
        null,
      );
    }

    final latestSync = enabled
        .map((a) => a.lastSyncTime)
        .whereType<DateTime>()
        .fold<DateTime?>(
          null,
          (prev, dt) => prev == null || dt.isAfter(prev) ? dt : prev,
        );

    if (enabled.every((a) => a.syncState == SyncConnectionState.offline)) {
      return (SyncConnectionState.offline, 'Offline', latestSync);
    }

    if (enabled.any(
      (a) => a.syncState == SyncConnectionState.synchronizationFailed,
    )) {
      final anyOk = enabled.any(
        (a) => a.syncState == SyncConnectionState.upToDate,
      );
      return anyOk
          ? (
              SyncConnectionState.partiallySynchronized,
              'Partially synchronized',
              latestSync,
            )
          : (
              SyncConnectionState.synchronizationFailed,
              'Synchronization failed',
              latestSync,
            );
    }

    if (enabled.any(
      (a) => a.syncState == SyncConnectionState.partiallySynchronized,
    )) {
      return (
        SyncConnectionState.partiallySynchronized,
        'Partially synchronized',
        latestSync,
      );
    }

    if (enabled.every(
      (a) =>
          a.syncState == SyncConnectionState.upToDate && a.lastSyncTime != null,
    )) {
      return (
        SyncConnectionState.upToDate,
        'Up to date · Last sync ${_formatSyncTime(latestSync)}',
        latestSync,
      );
    }

    return (SyncConnectionState.notConnected, 'Not connected', latestSync);
  }

  @override
  MailState build() {
    final repo = ref.read(mailRepositoryProvider);
    ref.onDispose(() {
      _autoSyncTimer?.cancel();
      _autoSyncTimer = null;
      _progressPollTimer?.cancel();
      _progressPollTimer = null;
      _idlePollTimer?.cancel();
      _idlePollTimer = null;
      _startupDeferredTimer?.cancel();
      _startupDeferredTimer = null;
      unawaited(repo.flushCst());
    });
    final initialUnified = EmailFolder.defaultUnifiedFolders();
    Future.microtask(() {
      if (ref.mounted) {
        unawaited(
          initializeOnStartup(
            safeRecoveryMode: NativeMailService.instance.startupRecoveryMode,
          ),
        );
      }
    });

    return MailState(
      isInitialLoadDone: false,
      activeAccount: EmailAccount.none,
      accounts: const [],
      unifiedFolders: initialUnified,
      customFolders: const [],
      tags: const [],
      messages: const [],
      selectedFolderId: 'uf_inbox',
      selectedMessage: null,
      syncConnectionState: SyncConnectionState.notConnected,
      syncStatus: 'Not connected',
    );
  }

  void refreshAutoSyncSchedule() {
    applySyncIntervalSetting(state.syncIntervalSetting);
  }

  void applySyncIntervalSetting(String setting) {
    _autoSyncTimer?.cancel();
    _autoSyncTimer = null;
    if (!ref.mounted || !state.autoSyncEnabled || state.isSyncPaused) {
      return;
    }

    final receivingState = ref.read(receivingConfigProvider);
    final globalFreq = receivingState.isLoaded
        ? receivingState.globalConfig.frequency
        : ReceivingFrequency.fromLabel(setting);

    bool hasAnyPollingAccount = globalFreq.duration != null;
    if (!hasAnyPollingAccount) {
      for (final acc in state.accounts) {
        if (!acc.isActive || !acc.autoSyncEnabled) continue;
        final eff = receivingState.effectiveConfigFor(acc.id);
        if (!eff.pauseSync &&
            eff.backgroundSyncEnabled &&
            eff.frequency.duration != null) {
          hasAnyPollingAccount = true;
          break;
        }
      }
    }
    if (!hasAnyPollingAccount) {
      return;
    }

    final now = DateTime.now();
    for (final acc in state.accounts) {
      _lastAutoPollAt.putIfAbsent(acc.id, () => now);
    }

    // Determine shortest active interval to avoid excessive timer wakeups while
    // still honoring per-account overrides (1/5/10/15/30/60 min or manual).
    var shortestMinutes = globalFreq.minutes > 0 ? globalFreq.minutes : 60;
    for (final acc in state.accounts) {
      final eff = receivingState.effectiveConfigFor(acc.id);
      if (eff.frequency.minutes > 0 && eff.frequency.minutes < shortestMinutes) {
        shortestMinutes = eff.frequency.minutes;
      }
    }
    final tickDuration = Duration(
      seconds: shortestMinutes <= 1 ? 30 : 60,
    );

    _autoSyncTimer = Timer.periodic(tickDuration, (_) {
      if (!ref.mounted || !state.autoSyncEnabled || state.isSyncPaused) return;
      final cfgState = ref.read(receivingConfigProvider);
      final current = DateTime.now();
      for (final acc in state.accounts) {
        if (!acc.isActive || !acc.autoSyncEnabled || !acc.hasCredentials) {
          continue;
        }
        if (_activeSyncAccountIds.contains(acc.id)) {
          continue;
        }
        final eff = cfgState.isLoaded
            ? cfgState.effectiveConfigFor(acc.id)
            : ReceivingPerformanceConfig(
                syncIntervalMinutes: ReceivingFrequency.fromLabel(
                  state.syncIntervalSetting,
                ).minutes,
              );
        final period = eff.frequency.duration;
        if (eff.pauseSync || !eff.backgroundSyncEnabled || period == null) {
          continue;
        }
        final last = _lastAutoPollAt[acc.id];
        if (last == null || current.difference(last) >= period) {
          _lastAutoPollAt[acc.id] = current;
          unawaited(triggerSendReceive(accountId: acc.id));
        }
      }
    });
  }

  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {
    await _repo.setDownloadSpeedLimit(bytesPerSec);
  }

  void setInboxType(String inboxType) {
    state = state.copyWith(inboxType: inboxType);
    _ensureValidSelection();
  }

  void applyMailSetting(String key, String value) {
    switch (key) {
      case 'reading_pane':
        state = state.copyWith(
          readingPaneLayout: value,
          isReadingPaneVisible: value != 'Hidden',
        );
        break;
      case 'inbox_type':
        setInboxType(value);
        break;
      case 'message_previews':
        final lines = switch (value) {
          'None' => 0,
          '1 line' => 1,
          '3 lines' => 3,
          _ => 2,
        };
        state = state.copyWith(previewMaxLines: lines);
        break;
      case 'reply_behavior':
        state = state.copyWith(defaultReplyBehavior: value);
        break;
      case 'undo_send_seconds':
        state = state.copyWith(
          undoSendSeconds: (int.tryParse(value) ?? 10).clamp(0, 30).toInt(),
        );
        break;
      case 'notify_sync_errors':
        state = state.copyWith(notifySyncErrors: value != 'false');
        break;
      case 'block_remote_images':
        state = state.copyWith(blockRemoteImages: value == 'true');
        break;
      case 'block_tracking':
        state = state.copyWith(blockTracking: value == 'true');
        break;
      case 'auto_sync_enabled':
        state = state.copyWith(autoSyncEnabled: value != 'false');
        applySyncIntervalSetting(state.syncIntervalSetting);
        break;
      case 'sync_interval':
        state = state.copyWith(syncIntervalSetting: value);
        applySyncIntervalSetting(value);
        break;
      case 'download_speed_limit':
        final limit = int.tryParse(value.trim()) ?? 0;
        _repo.setDownloadSpeedLimit(limit).catchError((e) {
          debugPrint('[MailNotifier] Failed to apply download_speed_limit: $e');
        });
        break;
      case 'speed_test_enabled':
        state = state.copyWith(speedTestEnabled: value == 'true');
        break;
      case 'speed_test_download_url':
        state = state.copyWith(speedTestDownloadUrl: value);
        break;
      case 'speed_test_upload_url':
        state = state.copyWith(speedTestUploadUrl: value);
        break;
      case 'sync_paused':
        state = state.copyWith(isSyncPaused: value == 'true');
        applySyncIntervalSetting(state.syncIntervalSetting);
        break;
      case 'custom_categories':
        final list = value
            .split(',')
            .map((e) => e.trim().toLowerCase())
            .where((e) => e.isNotEmpty && !builtInInboxCategories.contains(e))
            .toSet()
            .toList();
        state = state.copyWith(customCategories: list);
        break;
    }
  }

  Future<void> pauseSync() async {
    state = state.copyWith(isSyncPaused: true, syncStatus: 'Sync paused');
    _autoSyncTimer?.cancel();
    _autoSyncTimer = null;
    await _repo.setSetting('sync_paused', 'true');
    if (state.isSyncing) {
      await cancelSync();
    }
  }

  Future<void> resumeSync() async {
    state = state.copyWith(isSyncPaused: false);
    await _repo.setSetting('sync_paused', 'false');
    applySyncIntervalSetting(state.syncIntervalSetting);
    if (state.accounts.any((a) => a.isActive && a.hasCredentials)) {
      await triggerSendReceive();
    }
  }

  void _startIdlePolling() {
    if (!ref.mounted) return;
    _idlePollTimer?.cancel();
    unawaited(
      _repo.startIdleWatchers().catchError((Object error) {
        debugPrint('[MailNotifier] Failed to start idle watchers: $error');
      }),
    );
    _idlePollTimer = Timer.periodic(const Duration(seconds: 3), (_) {
      if (!ref.mounted) return;
      if (state.isSyncPaused || state.isSyncing) return;
      final updatedAccounts = _repo.pollIdleUpdates();
      if (updatedAccounts.isNotEmpty) {
        unawaited(triggerSendReceive(accountId: updatedAccounts.first));
      }
    });
  }

  Future<void> openExistingStorageForRecovery() async {
    final path = NativeMailService.instance.recoverableExistingStoragePath;
    if (path == null) {
      state = state.copyWith(
        startupError: () => 'No existing application storage folder was found in the Windows AppData location.',
      );
      return;
    }
    await _initializeAtRecoveryStorage(path);
  }

  Future<void> retryStartupMigration() async {
    final path = NativeMailService.instance.storageRoot;
    if (path == null) {
      await initializeOnStartup(safeRecoveryMode: true);
      return;
    }
    await _initializeAtRecoveryStorage(path);
  }

  Future<void> chooseStorageForRecovery() async {
    try {
      final path = await NativeMailService.instance.pickLocalDirectory();
      if (path == null) return;
      await _initializeAtRecoveryStorage(path);
    } catch (e) {
      if (!ref.mounted) return;
      state = state.copyWith(startupError: () => e.toString());
    }
  }

  Future<void> openStorageForRecovery(String path) => NativeMailService.instance
      .restartWithStoragePath(path, recoveryMode: true);

  Future<void> _initializeAtRecoveryStorage(String path) async {
    if (!ref.mounted) return;
    state = state.copyWith(
      isInitialLoadDone: false,
      isStartupInitializing: true,
      startupStage: () => 'Opening selected storage in safe recovery mode...',
      startupError: () => null,
    );
    try {
      await NativeMailService.instance.init(
        customStoragePath: path,
        persistCustomStoragePath: true,
      );
      await initializeOnStartup(safeRecoveryMode: true);
    } catch (e) {
      if (!ref.mounted) return;
      state = state.copyWith(
        isInitialLoadDone: false,
        isStartupInitializing: false,
        startupError: () => e.toString(),
      );
    }
  }

  Future<void> initializeOnStartup({bool safeRecoveryMode = false}) async {
    if (!ref.mounted) return;
    _startupDeferredTimer?.cancel();
    _startupDeferredTimer = null;
    final sw = Stopwatch()..start();
    state = state.copyWith(
      isInitialLoadDone: false,
      isStartupInitializing: true,
      startupStage: () => 'Starting CELESTIAL Mail...',
      startupError: () => null,
    );
    try {
      unawaited(
        NotificationService.instance.initialize().catchError((Object error) {
          debugPrint(
            '[MailNotifier] Notification initialization failed: $error',
          );
        }),
      );
      state = state.copyWith(startupStage: () => 'Opening database...');
      await loadPersistedData(initialStartupFastPath: true);
      if (!ref.mounted) return;
      if (state.startupError != null) return;
      debugPrint(
        '[StartupPerf] Fast-path data load completed in ${sw.elapsedMilliseconds}ms',
      );

      state = state.copyWith(startupStage: () => 'Loading preferences...');
      final settingsAfterLoad = await _repo.getSettings();
      if (!ref.mounted) return;
      for (final entry in settingsAfterLoad.entries) {
        applyMailSetting(entry.key, entry.value);
      }
      final interval = settingsAfterLoad['sync_interval'] ?? 'Every 5 minutes';
      try {
        await ref
            .read(receivingConfigProvider.notifier)
            .loadAllAccounts(state.accounts.map((a) => a.id).toList());
      } catch (_) {}
      final hasExplicitInterval = settingsAfterLoad.containsKey('sync_interval');
      final perfState = ref.read(receivingConfigProvider);
      final effectiveGlobalInterval =
          (perfState.isLoaded &&
                  (!hasExplicitInterval ||
                      perfState.globalConfig.syncIntervalMinutes != 5))
              ? perfState.globalConfig.frequency.label
              : interval;
      state = state.copyWith(syncIntervalSetting: effectiveGlobalInterval);
      applySyncIntervalSetting(effectiveGlobalInterval);

      state = state.copyWith(
        isStartupInitializing: false,
        startupStage: () => 'Ready',
      );
      debugPrint(
        '[StartupPerf] Interactive window ready in ${sw.elapsedMilliseconds}ms',
      );

      if (!safeRecoveryMode && state.accounts.isNotEmpty) {
        // Defer full mailbox hydration and background sync until after the
        // main window is interactive.
        _startupDeferredTimer?.cancel();
        _startupDeferredTimer = Timer(const Duration(milliseconds: 500), () {
          _startupDeferredTimer = null;
          if (!ref.mounted) return;
          if (state.messages.length >= 150) {
            unawaited(loadPersistedData(initialStartupFastPath: false));
          }
          _startIdlePolling();
          final syncOnStartup = settingsAfterLoad['sync_on_startup'] != 'false';
          final hasReadyAccount = state.accounts.any(
            (a) => a.isActive && a.hasCredentials,
          );
          if (syncOnStartup &&
              !state.isSyncPaused &&
              interval != 'Manual only' &&
              hasReadyAccount) {
            unawaited(triggerSendReceive());
          }
        });
      }
    } catch (e) {
      debugPrint('[MailNotifier] Failed to restore startup settings: $e');
      if (!ref.mounted) return;
      state = state.copyWith(
        isInitialLoadDone: false,
        isStartupInitializing: false,
        startupError: () => e.toString(),
      );
    }
  }

  Future<void> loadPersistedData({bool initialStartupFastPath = false}) async {
    try {
      if (state.isStartupInitializing) {
        state = state.copyWith(
          startupStage: () => 'Initializing mail engine...',
        );
      }
      await _repo.initialize();
      if (!ref.mounted) return;
      if (state.isStartupInitializing) {
        state = state.copyWith(
          startupStage: () => 'Loading accounts & folders...',
        );
      }
      final results = await Future.wait<dynamic>([
        _repo.getAccounts(),
        _repo.getMailboxCounts(),
        _repo.getTags(),
      ]);
      if (!ref.mounted) return;
      final realAccounts = results[0] as List<EmailAccount>;
      final counts = results[1] as MailboxCounts;
      final tags = results[2] as List<EmailTag>;
      final unified = _applyCountsToUnifiedFolders(counts);

      if (realAccounts.isEmpty) {
        state = state.copyWith(
          isInitialLoadDone: true,
          startupStage: () => 'Preparing your workspace...',
          startupError: () => null,
          accounts: const [],
          activeAccount: EmailAccount.none,
          messages: const [],
          tags: tags,
          mailboxCounts: counts,
          unifiedFolders: unified,
          selectedMessage: () => null,
          selectedAccountId: () => null,
          syncConnectionState: SyncConnectionState.notConnected,
          syncStatus: 'Not connected · No accounts configured',
          lastSyncTime: () => null,
        );
        return;
      }

      final activeAcc = realAccounts.any((a) => a.id == state.activeAccount.id)
          ? realAccounts.firstWhere((a) => a.id == state.activeAccount.id)
          : realAccounts.where((a) => a.isActive).firstOrNull ??
                realAccounts.first;
      final selectedAccount =
          realAccounts
              .where((a) => a.id == state.selectedAccountId)
              .firstOrNull ??
          activeAcc;
      const globalViewIds = {
        'uf_inbox',
        'uf_unread',
        'uf_starred',
        'uf_important',
        'uf_sent',
        'uf_drafts',
        'uf_archive',
        'uf_trash',
      };
      final keepGlobalView =
          state.selectedAccountId == null &&
          globalViewIds.contains(state.selectedFolderId);
      final selectedFolderExists = selectedAccount.folders.any(
        (folder) => folder.id == state.selectedFolderId,
      );
      final accountInboxId =
          selectedAccount.folders
              .where((folder) => folder.type == FolderType.inbox)
              .firstOrNull
              ?.id ??
          selectedAccount.folders.firstOrNull?.id ??
          'uf_unread';

      final fetchLimit = initialStartupFastPath ? 150 : 1000;
      final allMessages = await _repo.getMessagesSummary(
        'ALL',
        limit: fetchLimit,
      );
      if (!ref.mounted) return;
      final (connState, statusText, latestSync) = _deriveAggregateStatus(
        realAccounts,
      );

      // Preserve current selection if still valid, otherwise select first filtered message
      final nextState = state.copyWith(
        isInitialLoadDone: true,
        accounts: realAccounts,
        activeAccount: activeAcc,
        messages: allMessages,
        hasMoreMessages: allMessages.length >= fetchLimit,
        tags: tags,
        mailboxCounts: counts,
        unifiedFolders: unified,
        selectedAccountId: () => keepGlobalView ? null : selectedAccount.id,
        selectedFolderId: keepGlobalView
            ? state.selectedFolderId
            : selectedFolderExists
            ? state.selectedFolderId
            : accountInboxId,
        syncConnectionState: state.isSyncing
            ? state.syncConnectionState
            : connState,
        syncStatus: state.isSyncing ? state.syncStatus : statusText,
        lastSyncTime: () => latestSync,
      );

      final filtered = nextState.filteredMessages;
      final preservedSel = state.selectedMessage != null
          ? filtered.where((m) => m.id == state.selectedMessage!.id).firstOrNull
          : null;

      state = nextState.copyWith(
        selectedMessage: () => preservedSel ?? filtered.firstOrNull,
        startupStage: () => 'Preparing your workspace...',
        startupError: () => null,
      );
    } catch (e) {
      debugPrint('[MailProvider] Persistent load error: $e');
      if (!ref.mounted) return;
      state = state.copyWith(
        isInitialLoadDone: !state.isStartupInitializing,
        isStartupInitializing: false,
        startupError: state.isStartupInitializing
            ? () => e.toString()
            : () => null,
        syncConnectionState: SyncConnectionState.synchronizationFailed,
        syncStatus: 'Storage error: $e',
      );
    }
  }

  Future<void> _refreshCountsFromDb() async {
    try {
      final counts = await _repo.getMailboxCounts();
      final unified = _applyCountsToUnifiedFolders(counts);
      final updatedAccounts = await Future.wait(
        state.accounts.map((acc) async {
          final folders = await _repo.getAccountFolders(acc.id);
          final accCount = counts.accountCounts[acc.id];
          return acc.copyWith(
            folders: folders,
            totalCount: accCount?.total ?? acc.totalCount,
            unreadCount: accCount?.unread ?? acc.unreadCount,
          );
        }),
      );

      state = state.copyWith(
        accounts: updatedAccounts,
        mailboxCounts: counts,
        unifiedFolders: unified,
      );
    } catch (e) {
      debugPrint('[MailProvider] Count refresh notice: $e');
    }
  }

  void setActiveAccount(EmailAccount account) {
    state = state.copyWith(activeAccount: account);
  }

  void selectUnifiedScope() {
    state = state.copyWith(
      selectedAccountId: () => null,
      selectedTagId: () => null,
      isFocusedReadingOpen: false,
    );
    _ensureValidSelection();
  }

  void selectAccountScope(EmailAccount account) {
    final inboxId =
        account.folders
            .where((f) => f.type == FolderType.inbox)
            .firstOrNull
            ?.id ??
        'uf_inbox';
    state = state.copyWith(
      activeAccount: account,
      selectedAccountId: () => account.id,
      selectedFolderId: inboxId,
      selectedTagId: () => null,
      searchQuery: '',
      isSearchResultsActive: false,
      isAdvancedSearchOpen: false,
      isComposeOpen: false,
      composePrefill: () => null,
      multiSelectedIds: {},
      isFocusedReadingOpen: false,
      loadExternalImages: false,
    );
    _ensureValidSelection();
  }

  void selectFolder(String folderId, {bool preserveAccount = false}) {
    state = state.copyWith(
      selectedFolderId: folderId,
      selectedTagId: () => null,
      selectedAccountId: preserveAccount
          ? () => state.selectedAccountId
          : () => null,
      searchQuery: '',
      isSearchResultsActive: false,
      isAdvancedSearchOpen: false,
      isComposeOpen: false,
      composePrefill: () => null,
      multiSelectedIds: {},
      isFocusedReadingOpen: false,
      loadExternalImages: false,
    );
    _ensureValidSelection();
  }

  void selectTag(String tagId) {
    state = state.copyWith(
      selectedTagId: () => tagId,
      searchQuery: '',
      isSearchResultsActive: false,
      isAdvancedSearchOpen: false,
      isComposeOpen: false,
      composePrefill: () => null,
      multiSelectedIds: {},
      isFocusedReadingOpen: false,
      loadExternalImages: false,
    );
    _ensureValidSelection();
  }

  void selectAccountFolder(String accountId, String folderId) {
    final acc = state.accounts.where((a) => a.id == accountId).firstOrNull;
    state = state.copyWith(
      activeAccount: acc ?? state.activeAccount,
      selectedAccountId: () => accountId,
      selectedFolderId: folderId,
      selectedTagId: () => null,
      searchQuery: '',
      isSearchResultsActive: false,
      isAdvancedSearchOpen: false,
      isComposeOpen: false,
      composePrefill: () => null,
      multiSelectedIds: {},
      isFocusedReadingOpen: false,
      loadExternalImages: false,
    );
    _ensureValidSelection();
  }

  void openFocusedReading(EmailMessage message) {
    selectMessage(message);
    state = state.copyWith(isFocusedReadingOpen: true);
  }

  void closeFocusedReading() {
    state = state.copyWith(isFocusedReadingOpen: false);
  }

  Future<void> loadMoreMessages() async {
    if (!state.hasMoreMessages) return;
    final more = await _repo.getMessages(
      'ALL',
      limit: 5000,
      offset: state.messages.length,
    );
    if (more.isEmpty) {
      state = state.copyWith(hasMoreMessages: false);
      return;
    }
    final existingIds = state.messages.map((m) => m.id).toSet();
    final combined = [
      ...state.messages,
      ...more.where((m) => !existingIds.contains(m.id)),
    ];
    state = state.copyWith(
      messages: combined,
      hasMoreMessages: more.length >= 5000,
    );
  }

  Future<void> openMessageById(String messageId) async {
    final target = state.messages.where((m) => m.id == messageId).firstOrNull;
    if (target == null) return;
    final account = state.accounts
        .where((candidate) => candidate.id == target.accountId)
        .firstOrNull;
    state = state.copyWith(
      activeAccount: account ?? state.activeAccount,
      selectedFolderId: target.folderId,
      selectedTagId: () => null,
      selectedAccountId: () => target.accountId,
      isSearchResultsActive: false,
    );
    selectMessage(target);
  }

  void selectMessage(EmailMessage? message) {
    final isCurrentlyFetching =
        message != null && _fetchingBodyIds.contains(message.id);
    state = state.copyWith(
      selectedMessage: () => message,
      loadExternalImages: false,
      loadingMessageBodyId: () => isCurrentlyFetching ? message.id : null,
      messageBodyError: () => null,
    );
    if (message != null && !message.isRead) {
      markAsRead(message.id, true);
    }
    if (message != null &&
        message.bodyText.trim().isEmpty &&
        (message.bodyHtml == null || message.bodyHtml!.trim().isEmpty) &&
        !_fetchingBodyIds.contains(message.id)) {
      _hydrateMessageBody(message.id);
    }
  }

  Future<void> retryFetchMessageBody(String messageId) async {
    if (_fetchingBodyIds.contains(messageId)) return;
    await _hydrateMessageBody(messageId);
  }

  Future<void> _hydrateMessageBody(String messageId) async {
    _fetchingBodyIds.add(messageId);
    try {
      // First load full body from local SQLite (<0.5ms, zero network) when list used summary mode.
      final localDetail = await _repo.getMessageDetail(messageId);
      if (localDetail != null &&
          (localDetail.bodyText.trim().isNotEmpty ||
              (localDetail.bodyHtml != null &&
                  localDetail.bodyHtml!.trim().isNotEmpty))) {
        final updatedList = state.messages
            .map((m) => m.id == messageId ? localDetail : m)
            .toList();
        final selected = state.selectedMessage?.id == messageId
            ? localDetail
            : state.selectedMessage;
        state = state.copyWith(
          messages: updatedList,
          selectedMessage: () => selected,
          loadingMessageBodyId: () => state.loadingMessageBodyId == messageId
              ? null
              : state.loadingMessageBodyId,
          messageBodyError: () => state.selectedMessage?.id == messageId
              ? null
              : state.messageBodyError,
        );
        return;
      }

      if (!messageId.startsWith('msg_')) {
        return;
      }

      if (state.selectedMessage?.id == messageId) {
        state = state.copyWith(
          loadingMessageBodyId: () => messageId,
          messageBodyError: () => null,
        );
      }
      final hydrated = await _repo.fetchMessageBody(messageId);
      final updatedList = state.messages
          .map((m) => m.id == messageId ? hydrated : m)
          .toList();
      final selected = state.selectedMessage?.id == messageId
          ? hydrated
          : state.selectedMessage;
      state = state.copyWith(
        messages: updatedList,
        selectedMessage: () => selected,
        loadingMessageBodyId: () =>
            state.loadingMessageBodyId == messageId ? null : state.loadingMessageBodyId,
        messageBodyError: () =>
            state.selectedMessage?.id == messageId ? null : state.messageBodyError,
      );
    } catch (e) {
      debugPrint(
        '[MailNotifier] On-demand body fetch failed for $messageId: $e',
      );
      if (state.selectedMessage?.id == messageId) {
        state = state.copyWith(
          loadingMessageBodyId: () => null,
          messageBodyError: () =>
              e.toString().replaceFirst('Exception: ', '').trim(),
        );
      }
    } finally {
      _fetchingBodyIds.remove(messageId);
    }
  }

  void toggleSelectMessageId(String id) {
    final updated = Set<String>.from(state.multiSelectedIds);
    if (updated.contains(id)) {
      updated.remove(id);
    } else {
      updated.add(id);
    }
    state = state.copyWith(multiSelectedIds: updated);
  }

  void setSearchQuery(String query) {
    state = state.copyWith(searchQuery: query, isSearchResultsActive: false);
    _ensureValidSelection();
  }

  Future<int> performAdvancedSearch({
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
  }) async {
    final results = await _repo.searchMessages(
      sender: sender,
      recipient: recipient,
      subject: subject,
      body: body,
      accountId: accountId,
      tagId: tagId,
      hasAttachments: hasAttachments,
      isRead: isRead,
      dateFrom: dateFrom,
      dateTo: dateTo,
      quickQuery: quickQuery,
      useIndex: useIndex,
    );

    state = state.copyWith(
      messages: results,
      isSearchResultsActive: true,
      isAdvancedSearchOpen: false,
      isComposeOpen: false,
      composePrefill: () => null,
      selectedMessage: () => results.firstOrNull,
    );
    return results.length;
  }

  Future<void> clearSearchResults() async {
    state = state.copyWith(searchQuery: '', isSearchResultsActive: false);
    await loadPersistedData();
  }

  void setMessageFilter(MessageFilter filter) {
    state = state.copyWith(filter: filter);
    _ensureValidSelection();
  }

  void setSort(MessageSort sort) {
    state = state.copyWith(sort: sort);
  }

  void setMessageSort(MessageSort sort) => setSort(sort);

  void toggleExternalImages() {
    state = state.copyWith(loadExternalImages: !state.loadExternalImages);
  }

  Future<void> markAsRead(String messageId, bool isRead) async {
    await _repo.markRead(messageId, isRead);
    final updated = state.messages.map((m) {
      if (m.id == messageId) return m.copyWith(isRead: isRead);
      return m;
    }).toList();
    _updateMessages(updated);
    await _refreshCountsFromDb();
  }

  Future<void> toggleStar(String messageId) async {
    final msg = state.messages.where((m) => m.id == messageId).firstOrNull;
    if (msg == null) return;
    final nextStarred = !msg.isStarred;
    await _repo.setStarred(messageId, nextStarred);
    final updated = state.messages.map((m) {
      if (m.id == messageId) return m.copyWith(isStarred: nextStarred);
      return m;
    }).toList();
    _updateMessages(updated);
    await _refreshCountsFromDb();
  }

  Future<void> toggleImportant(String messageId) async {
    final msg = state.messages.where((m) => m.id == messageId).firstOrNull;
    if (msg == null) return;
    final nextImportant = !msg.isImportant;
    await _repo.setImportant(messageId, nextImportant);
    final updated = state.messages.map((m) {
      if (m.id == messageId) return m.copyWith(isImportant: nextImportant);
      return m;
    }).toList();
    _updateMessages(updated);
  }

  Future<void> archiveMessage(String messageId) async {
    await moveMessage(messageId, 'uf_archive');
  }

  Future<void> deleteMessage(String messageId) async {
    final msg = state.messages.where((m) => m.id == messageId).firstOrNull;
    final inTrash =
        msg != null &&
        (msg.folderId.toLowerCase().contains('trash') ||
            msg.folderId.toLowerCase().contains('bin'));

    if (inTrash) {
      await _repo.deleteMessage(messageId);
      final updated = state.messages.where((m) => m.id != messageId).toList();
      _updateMessages(updated);
      await _refreshCountsFromDb();
    } else {
      await moveMessage(messageId, 'uf_trash');
    }
  }

  Future<void> moveMessage(String messageId, String targetFolderId) async {
    final resolvedFolderId = await _repo.moveMessage(messageId, targetFolderId);
    final updated = state.messages.map((m) {
      if (m.id == messageId) return m.copyWith(folderId: resolvedFolderId);
      return m;
    }).toList();
    _updateMessages(updated);
    await _refreshCountsFromDb();
  }

  Future<void> copyMessage(String messageId, String targetFolderId) async {
    await NativeMailService.instance.copyMessage(messageId, targetFolderId);
    await loadPersistedData();
  }

  Future<void> moveMessagesBatch(
    List<String> messageIds,
    String targetFolderId,
  ) async {
    if (messageIds.isEmpty) return;
    await NativeMailService.instance.moveMessagesBatch(
      messageIds,
      targetFolderId,
    );
    await loadPersistedData();
  }

  Future<void> copyMessagesBatch(
    List<String> messageIds,
    String targetFolderId,
  ) async {
    if (messageIds.isEmpty) return;
    await NativeMailService.instance.copyMessagesBatch(
      messageIds,
      targetFolderId,
    );
    await loadPersistedData();
  }

  Future<void> createFolder({
    required String accountId,
    required String name,
    String? parentId,
  }) async {
    await NativeMailService.instance.createFolder(
      accountId: accountId,
      name: name,
      parentId: parentId,
    );
    await loadPersistedData();
  }

  Future<void> renameFolder(String folderId, String newName) async {
    await NativeMailService.instance.renameFolder(folderId, newName);
    await loadPersistedData();
  }

  Future<void> deleteFolder(String folderId) async {
    await NativeMailService.instance.deleteFolder(folderId);
    await loadPersistedData();
  }

  Future<void> moveFolder(String folderId, {String? newParentId}) async {
    await NativeMailService.instance.moveFolder(
      folderId,
      newParentId: newParentId,
    );
    await loadPersistedData();
  }

  Future<void> setFolderFavorite(String folderId, bool isFavorite) async {
    await NativeMailService.instance.setFolderFavorite(folderId, isFavorite);
    await loadPersistedData();
  }

  Future<void> toggleTag(String messageId, String tagId) async {
    final attached = await _repo.toggleMessageTag(messageId, tagId);
    final updated = state.messages.map((m) {
      if (m.id == messageId) {
        final currentTags = List<String>.from(m.tagIds);
        if (attached && !currentTags.contains(tagId)) {
          currentTags.add(tagId);
        } else if (!attached) {
          currentTags.remove(tagId);
        }
        return m.copyWith(tagIds: currentTags);
      }
      return m;
    }).toList();
    _updateMessages(updated);
  }

  Future<void> createTag(String name, Color color) async {
    if (name.trim().isEmpty) return;
    final tag = await _repo.saveTag(name: name.trim(), color: color);
    state = state.copyWith(tags: [...state.tags, tag]);
  }

  void setComposeOpen(bool open, {ComposeDraftPrefill? prefill}) {
    state = state.copyWith(
      isComposeOpen: open,
      composePrefill: () => open ? prefill : null,
      isAdvancedSearchOpen: open ? false : state.isAdvancedSearchOpen,
    );
  }

  void setLoadExternalImages(bool load) {
    state = state.copyWith(loadExternalImages: load);
  }

  void toggleSyncMonitor() {
    state = state.copyWith(isSyncMonitorExpanded: !state.isSyncMonitorExpanded);
  }

  void setSyncMonitorExpanded(bool expanded) {
    state = state.copyWith(isSyncMonitorExpanded: expanded);
  }

  Future<void> cancelSync() async {
    if (!state.isSyncing) return;
    await _repo.cancelSync(state.syncProgress.accountId);
    state = state.copyWith(
      syncStatus: 'Cancelling synchronization…',
      syncProgress: SyncProgressSnapshot(
        isSyncing: state.syncProgress.isSyncing,
        accountId: state.syncProgress.accountId,
        accountName: state.syncProgress.accountName,
        protocol: state.syncProgress.protocol,
        phase: state.syncProgress.phase,
        connectionStatus: 'Cancelling…',
        currentFolder: state.syncProgress.currentFolder,
        messagesDiscovered: state.syncProgress.messagesDiscovered,
        messagesDownloaded: state.syncProgress.messagesDownloaded,
        messagesRemaining: state.syncProgress.messagesRemaining,
        totalBytesDownloaded: state.syncProgress.totalBytesDownloaded,
        currentBytesPerSec: state.syncProgress.currentBytesPerSec,
        averageBytesPerSec: state.syncProgress.averageBytesPerSec,
        mailDownloadMbps: state.syncProgress.mailDownloadMbps,
        elapsedMs: state.syncProgress.elapsedMs,
        estimatedRemainingMs: state.syncProgress.estimatedRemainingMs,
        mailLatencyMs: state.syncProgress.mailLatencyMs,
        internetSpeedTest: state.syncProgress.internetSpeedTest,
        cancellationRequested: true,
        errorMessage: state.syncProgress.errorMessage,
      ),
    );
  }

  Future<InternetSpeedProbeResult?> runSpeedTest({
    String? overrideDownloadUrl,
    String? overrideUploadUrl,
  }) async {
    final dlUrl = (overrideDownloadUrl ?? state.speedTestDownloadUrl).trim();
    final upUrl = (overrideUploadUrl ?? state.speedTestUploadUrl).trim();
    if (!state.speedTestEnabled && overrideDownloadUrl == null) {
      return null;
    }
    if (dlUrl.isEmpty || state.isMeasuringSpeed) {
      return null;
    }
    state = state.copyWith(
      isMeasuringSpeed: true,
      internetSpeedProbe: () => InternetSpeedProbeResult(
        enabled: true,
        isRunning: true,
        endpoint: dlUrl,
      ),
    );
    try {
      final result = await _repo.measureNetworkSpeed(
        downloadUrl: dlUrl,
        uploadUrl: upUrl.isEmpty ? null : upUrl,
      );
      state = state.copyWith(
        isMeasuringSpeed: false,
        internetSpeedProbe: () => result,
      );
      return result;
    } catch (e) {
      final errResult = InternetSpeedProbeResult(
        enabled: true,
        isRunning: false,
        endpoint: dlUrl,
        error: e.toString().replaceFirst('Exception: ', ''),
        measuredAt: DateTime.now(),
      );
      state = state.copyWith(
        isMeasuringSpeed: false,
        internetSpeedProbe: () => errResult,
      );
      return errResult;
    }
  }

  void _startProgressPolling() {
    if (!ref.mounted) return;
    _progressPollTimer?.cancel();
    _lastIncrementalRefreshDownloaded = 0;
    _lastIncrementalRefreshAt = DateTime.now();
    _progressPollTimer = Timer.periodic(const Duration(milliseconds: 500), (_) {
      if (!ref.mounted) return;
      if (!state.isSyncing) return;
      final snap = _repo.getSyncProgress();
      final speedLabel = SyncProgressSnapshot.formatThroughput(
        snap.currentBytesPerSec,
      );
      final liveStatus = snap.cancellationRequested
          ? 'Cancelling synchronization…'
          : snap.messagesDiscovered > 0
          ? '${snap.phase.label} · ${snap.messagesDownloaded}/${snap.messagesDiscovered} ($speedLabel)'
          : '${snap.phase.label}…';

      if (!_sameProgressSnapshot(state.syncProgress, snap) ||
          state.syncStatus != liveStatus) {
        state = state.copyWith(
          syncProgress: snap,
          syncStatus: liveStatus,
          internetSpeedProbe: snap.internetSpeedTest != null
              ? () => snap.internetSpeedTest
              : null,
        );
      }

      // Periodically surface newly committed batches without reloading 2,000 full bodies
      final now = DateTime.now();
      if (!_isIncrementalRefreshing &&
          snap.messagesDownloaded >= _lastIncrementalRefreshDownloaded + 50 &&
          now.difference(_lastIncrementalRefreshAt).inMilliseconds >= 4000) {
        _isIncrementalRefreshing = true;
        _lastIncrementalRefreshDownloaded = snap.messagesDownloaded;
        _lastIncrementalRefreshAt = now;
        _refreshIncrementalCountsAndHeaders().whenComplete(() {
          _isIncrementalRefreshing = false;
        });
      }
    });
  }

  Future<void> _refreshIncrementalCountsAndHeaders() async {
    try {
      final results = await Future.wait<dynamic>([
        _repo.getMailboxCounts(),
        _repo.getMessagesSummary('ALL', limit: 200),
      ]);
      if (!ref.mounted) return;
      final counts = results[0] as MailboxCounts;
      final latest = results[1] as List<EmailMessage>;
      final unified = _applyCountsToUnifiedFolders(counts);
      // Merge newest 200 summaries with any already-loaded older/hydrated messages.
      final byId = <String, EmailMessage>{
        for (final m in state.messages) m.id: m,
      };
      for (final m in latest) {
        final existing = byId[m.id];
        if (existing != null &&
            (existing.bodyText.isNotEmpty || existing.bodyHtml != null)) {
          byId[m.id] = existing;
        } else {
          byId[m.id] = m;
        }
      }
      final merged = byId.values.toList()
        ..sort((a, b) => b.timestamp.compareTo(a.timestamp));
      state = state.copyWith(
        messages: merged,
        mailboxCounts: counts,
        unifiedFolders: unified,
      );
    } catch (_) {}
  }

  void _stopProgressPolling() {
    _progressPollTimer?.cancel();
    _progressPollTimer = null;
  }

  /// Triggers real synchronization for the selected account (or all enabled accounts),
  /// guarding against duplicate sync jobs *per account* while allowing distinct accounts
  /// to synchronize independently without false "already in progress" errors.
  Future<void> triggerSendReceive({
    String? accountId,
    bool allAccounts = false,
  }) async {
    if (!ref.mounted) return;

    if (state.accounts.isEmpty) {
      if (_activeSyncAccountIds.isEmpty) {
        state = state.copyWith(
          isSyncing: false,
          syncConnectionState: SyncConnectionState.notConnected,
          syncStatus: 'Not connected · Add an account to sync',
        );
      }
      return;
    }

    final targetId = allAccounts
        ? null
        : (accountId ?? state.selectedAccountId);
    final requestedTargets = targetId != null
        ? state.accounts.where((a) => a.id == targetId).toList()
        : state.accounts.where((a) => a.isActive).toList();

    if (requestedTargets.isEmpty) {
      if (_activeSyncAccountIds.isEmpty) {
        state = state.copyWith(
          isSyncing: false,
          syncConnectionState: SyncConnectionState.syncPaused,
          syncStatus: 'Sync paused',
        );
      }
      return;
    }

    // Filter out only accounts that are genuinely already syncing right now.
    final targets = requestedTargets
        .where((a) => !_activeSyncAccountIds.contains(a.id))
        .toList();
    if (targets.isEmpty) {
      return;
    }

    final reservedIds = targets.map((a) => a.id).toList();
    _activeSyncAccountIds.addAll(reservedIds);

    state = state.copyWith(
      isSyncing: true,
      syncConnectionState: SyncConnectionState.connecting,
      syncStatus: 'Connecting…',
      currentSyncAccountName: () => targets.first.displayName,
      syncRetrievedCount: 0,
      syncUpdatedCount: 0,
      syncErrors: const [],
      syncProgress: SyncProgressSnapshot(
        isSyncing: true,
        accountId: targets.first.id,
        accountName: targets.first.displayName,
        protocol: targets.first.incomingProtocol,
        phase: SyncPhase.connecting,
        connectionStatus: 'Connecting…',
      ),
    );
    _startProgressPolling();

    int totalRetrieved = 0;
    int totalUpdated = 0;
    final allErrors = <String>[];
    final results = <AccountSyncResult>[];

    try {
      for (int i = 0; i < targets.length; i++) {
        final acc = targets[i];

        state = state.copyWith(
          syncConnectionState: SyncConnectionState.synchronizing,
          currentSyncAccountName: () => acc.displayName,
          syncStatus: targets.length > 1
              ? 'Synchronizing ${acc.displayName} (${i + 1}/${targets.length})…'
              : 'Synchronizing ${acc.displayName}…',
        );

        try {
          final res = await _repo.syncAccount(acc.id);
          if (!ref.mounted) return;
          results.add(res);
          totalRetrieved += res.messagesRetrieved;
          totalUpdated += res.messagesUpdated;
          allErrors.addAll(res.errors);
          if (res.state == SyncConnectionState.cancelled) {
            break;
          }
        } catch (e) {
          final errStr = e.toString().replaceFirst('Exception: ', '');
          final isAlreadyRunning = errStr.toLowerCase().contains(
            'already in progress',
          );
          if (isAlreadyRunning) {
            results.add(
              AccountSyncResult(
                accountId: acc.id,
                state: SyncConnectionState.synchronizing,
                message: 'Synchronization is already running for ${acc.displayName}.',
              ),
            );
            continue;
          }
          allErrors.add('${acc.displayName}: $errStr');
          results.add(
            AccountSyncResult(
              accountId: acc.id,
              state: SyncConnectionState.synchronizationFailed,
              message: errStr,
              errors: [errStr],
            ),
          );
        } finally {
          _activeSyncAccountIds.remove(acc.id);
        }
      }

      if (_activeSyncAccountIds.isEmpty) {
        _stopProgressPolling();
      }
      final finalProgress = _repo.getSyncProgress();
      final previousIds = state.messages.map((m) => m.id).toSet();

      // Reload fresh SQLite messages, accounts, folders, and DB counts
      await loadPersistedData();
      if (!ref.mounted) return;

      if (totalRetrieved > 0) {
        final newlyArrived = state.messages
            .where((m) => !previousIds.contains(m.id))
            .toList();
        if (newlyArrived.isNotEmpty) {
          await ref
              .read(rulesProvider.notifier)
              .applyToMessages(newlyArrived, this);
          if (!ref.mounted) return;
        }
        final newUnread =
            state.messages
                .where((m) => !previousIds.contains(m.id) && !m.isRead)
                .toList()
              ..sort((a, b) => b.timestamp.compareTo(a.timestamp));
        if (newUnread.isNotEmpty) {
          final settingsMap = await _repo.getSettings();
          if (!ref.mounted) return;
          final prefs = NotificationPreferences.fromSettingsMap(settingsMap);
          for (final msg in newUnread.take(5)) {
            await NotificationService.instance.showNewMailNotification(
              msg,
              prefs,
            );
            if (!ref.mounted) return;
          }
        }
      }

      final anySuccess = results.any(
        (r) => r.state == SyncConnectionState.upToDate,
      );
      final allSuccessful =
          results.isNotEmpty &&
          results.every((r) => r.state == SyncConnectionState.upToDate) &&
          allErrors.isEmpty;
      final anyCancelled = results.any(
        (r) => r.state == SyncConnectionState.cancelled,
      );
      final anyPartial = results.any(
        (r) => r.state == SyncConnectionState.partiallySynchronized,
      );
      final anyAuth = results.any(
        (r) => r.state == SyncConnectionState.authenticationRequired,
      );
      final anyStillRunning = results.any(
        (r) => r.state == SyncConnectionState.synchronizing,
      );
      final allOffline =
          results.isNotEmpty &&
          results.every((r) => r.state == SyncConnectionState.offline);

      final SyncConnectionState finalState;
      final String finalMessage;
      final completedAt =
          results
              .map((result) => result.timestamp)
              .whereType<DateTime>()
              .fold<DateTime?>(
                null,
                (latest, timestamp) =>
                    latest == null || timestamp.isAfter(latest)
                    ? timestamp
                    : latest,
              ) ??
          state.lastSyncTime;

      if (anyCancelled) {
        finalState = SyncConnectionState.cancelled;
        finalMessage = 'Synchronization cancelled · $totalRetrieved saved';
      } else if (allSuccessful) {
        finalState = SyncConnectionState.upToDate;
        final detail = totalRetrieved > 0 || totalUpdated > 0
            ? ' ($totalRetrieved new, $totalUpdated updated)'
            : '';
        finalMessage = 'Up to date · Last sync just now$detail';
      } else if (anySuccess || anyPartial) {
        finalState = SyncConnectionState.partiallySynchronized;
        finalMessage =
            'Partially synchronized ($totalRetrieved retrieved, ${allErrors.length} error(s))';
      } else if (anyAuth) {
        finalState = SyncConnectionState.authenticationRequired;
        finalMessage = allErrors.isNotEmpty
            ? allErrors.first
            : 'Authentication required';
      } else if (allOffline) {
        finalState = SyncConnectionState.offline;
        finalMessage = 'Offline · Unable to reach mail server';
      } else if (anyStillRunning && allErrors.isEmpty) {
        finalState = SyncConnectionState.synchronizing;
        finalMessage = results.first.message;
      } else {
        finalState = SyncConnectionState.synchronizationFailed;
        finalMessage = allErrors.isNotEmpty
            ? 'Synchronization failed: ${allErrors.first}'
            : 'Synchronization failed';
      }

      state = state.copyWith(
        isSyncing: _activeSyncAccountIds.isNotEmpty,
        syncConnectionState: finalState,
        syncStatus: finalMessage,
        currentSyncAccountName: _activeSyncAccountIds.isEmpty
            ? () => null
            : state.currentSyncAccountName != null
                ? () => state.currentSyncAccountName
                : null,
        syncRetrievedCount: totalRetrieved,
        syncUpdatedCount: totalUpdated,
        syncErrors: allErrors,
        lastSyncTime: () => completedAt,
        syncProgress: finalProgress,
      );
    } catch (e) {
      if (_activeSyncAccountIds.isEmpty) {
        _stopProgressPolling();
      }
      if (!ref.mounted) return;
      state = state.copyWith(
        isSyncing: _activeSyncAccountIds.isNotEmpty,
        syncConnectionState: SyncConnectionState.synchronizationFailed,
        syncStatus:
            'Synchronization failed: ${e.toString().replaceFirst('Exception: ', '')}',
        currentSyncAccountName: () => null,
        syncErrors: [e.toString().replaceFirst('Exception: ', '')],
        syncProgress: _repo.getSyncProgress(),
      );
    } finally {
      for (final id in reservedIds) {
        _activeSyncAccountIds.remove(id);
      }
      if (_activeSyncAccountIds.isEmpty) {
        _stopProgressPolling();
      }
    }
  }

  void cancelPendingSend() {
    final pending = _pendingSendCancellation;
    if (pending != null && !pending.isCompleted) pending.complete();
  }

  Future<EmailMessage> sendEmail({
    required String fromAccountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
    String? bodyHtml,
    List<EmailAttachment> attachments = const [],
    bool closeComposeOnSuccess = true,
    bool honorUndoSendDelay = false,
    String? replyTo,
    DateTime? scheduledAt,
    String? identityName,
    String? identityEmail,
  }) async {
    final undoSeconds = state.undoSendSeconds;
    if (honorUndoSendDelay && undoSeconds > 0) {
      final cancellation = Completer<void>();
      _pendingSendCancellation = cancellation;
      state = state.copyWith(syncStatus: 'Sending in $undoSeconds seconds…');
      var cancelled = false;
      try {
        await cancellation.future.timeout(Duration(seconds: undoSeconds));
        cancelled = true;
      } on TimeoutException {
        // The undo window expired; continue with SMTP submission.
      } finally {
        if (identical(_pendingSendCancellation, cancellation)) {
          _pendingSendCancellation = null;
        }
      }
      if (cancelled) {
        state = state.copyWith(syncStatus: 'Send cancelled · draft preserved');
        throw const SendCancelledException();
      }
    }

    state = state.copyWith(syncStatus: 'Sending email via SMTP…');

    try {
      final sentMsg = await _repo.sendEmail(
        accountId: fromAccountId,
        to: to,
        cc: cc,
        bcc: bcc,
        subject: subject,
        bodyText: bodyText,
        bodyHtml: bodyHtml,
        attachments: attachments,
        replyTo: replyTo,
        scheduledAt: scheduledAt,
        identityName: identityName,
        identityEmail: identityEmail,
      );

      // Reload messages and DB counts so Sent folder and counts reflect SQLite
      await loadPersistedData();

      state = state.copyWith(
        isComposeOpen: closeComposeOnSuccess ? false : state.isComposeOpen,
        composePrefill: closeComposeOnSuccess ? () => null : null,
        syncStatus: 'Message sent via SMTP',
      );

      return sentMsg;
    } catch (e) {
      state = state.copyWith(
        syncStatus:
            'SMTP send failed: ${e.toString().replaceFirst('Exception: ', '')}',
      );
      rethrow;
    }
  }

  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) async {
    final draft = await _repo.saveDraft(
      id: id,
      accountId: accountId,
      to: to,
      cc: cc,
      bcc: bcc,
      subject: subject,
      bodyText: bodyText,
    );
    await loadPersistedData();
    return draft;
  }

  void openCompose({ComposeDraftPrefill? prefill}) {
    state = state.copyWith(
      isComposeOpen: true,
      composePrefill: () => prefill,
      isAdvancedSearchOpen: false,
    );
  }

  void closeCompose() {
    state = state.copyWith(isComposeOpen: false, composePrefill: () => null);
  }

  void toggleReadingPane() {
    if (!state.isReadingPaneVisible || state.readingPaneLayout == 'Hidden') {
      final restored = state.readingPaneLayout == 'Hidden'
          ? 'Right'
          : state.readingPaneLayout;
      state = state.copyWith(
        isReadingPaneVisible: true,
        readingPaneLayout: restored,
      );
      _repo.setSetting('reading_pane', restored);
    } else {
      state = state.copyWith(isReadingPaneVisible: false);
    }
  }

  void setReadingPaneLayout(String layout) {
    state = state.copyWith(
      readingPaneLayout: layout,
      isReadingPaneVisible: layout != 'Hidden',
      isFocusedReadingOpen: false,
    );
    _repo.setSetting('reading_pane', layout);
  }

  void openAdvancedSearch() {
    state = state.copyWith(isAdvancedSearchOpen: true, isComposeOpen: false);
  }

  void closeAdvancedSearch() {
    state = state.copyWith(isAdvancedSearchOpen: false);
  }

  Future<EmailAccount> addAccount({
    required String displayName,
    required String emailAddress,
    required ProviderType providerType,
    required AuthMode authMode,
    String password = '',
    String? imapHost,
    int? imapPort,
    bool imapSsl = true,
    String? smtpHost,
    int? smtpPort,
    bool smtpSsl = true,
    String incomingProtocol = 'imap',
  }) async {
    final authModeStr = switch (authMode) {
      AuthMode.oauth2 => 'oauth2',
      AuthMode.appPassword => 'app_password',
      AuthMode.plainPassword => 'password',
      AuthMode.localArchive => 'local',
    };

    final newAccount = await _repo.addAccount(
      email: emailAddress,
      displayName: displayName,
      password: password,
      providerType: providerType,
      incomingProtocol: incomingProtocol,
      authMode: authModeStr,
      imapHost: imapHost,
      imapPort: imapPort,
      imapSsl: imapSsl,
      smtpHost: smtpHost,
      smtpPort: smtpPort,
      smtpSsl: smtpSsl,
    );

    await loadPersistedData();

    final loadedAccount =
        state.accounts
            .where((account) => account.id == newAccount.id)
            .firstOrNull ??
        newAccount;
    final inboxFolderId =
        loadedAccount.folders
            .where((folder) => folder.type == FolderType.inbox)
            .firstOrNull
            ?.id ??
        loadedAccount.folders.firstOrNull?.id ??
        'uf_unread';

    state = state.copyWith(
      activeAccount: newAccount,
      selectedAccountId: () => newAccount.id,
      selectedFolderId: inboxFolderId,
      syncConnectionState: SyncConnectionState.connecting,
      syncStatus: 'Connecting ${newAccount.emailAddress}…',
    );

    // Trigger real initial sync for the new account
    triggerSendReceive(accountId: newAccount.id);

    return newAccount;
  }

  Future<void> removeAccount(String accountId) async {
    await _repo.removeAccount(accountId);
    await loadPersistedData();
  }

  Future<void> setAccountAutoSync(String accountId, bool enabled) async {
    await _repo.setSetting('account_auto_sync.$accountId', enabled.toString());
    await loadPersistedData();
  }

  void setCategoryFilter(String category) {
    state = state.copyWith(selectedCategory: category.toLowerCase());
    _ensureValidSelection();
  }

  void toggleThreadGrouping() {
    state = state.copyWith(groupByThread: !state.groupByThread);
  }

  void setInboxDensity(String density) {
    state = state.copyWith(inboxDensity: density);
  }

  Future<void> toggleMessagePinned(String messageId) async {
    final target = state.messages.where((m) => m.id == messageId).firstOrNull;
    if (target == null) return;
    final next = !target.isPinned;
    await _repo.setMessagePinned(messageId, next);
    final updated = state.messages
        .map((m) => m.id == messageId ? m.copyWith(isPinned: next) : m)
        .toList();
    _updateMessages(updated);
  }

  Future<void> snoozeMessage(String messageId, DateTime? until) async {
    await _repo.setMessageSnoozed(messageId, until);
    final updated = state.messages
        .map(
          (m) => m.id == messageId ? m.copyWith(snoozedUntil: () => until) : m,
        )
        .toList();
    _updateMessages(updated);
  }

  Future<void> addCustomCategory(String rawCategory) async {
    final norm = rawCategory.trim().toLowerCase().replaceAll(',', '');
    if (norm.isEmpty ||
        norm == 'all' ||
        builtInInboxCategories.contains(norm)) {
      return;
    }
    if (!state.customCategories.contains(norm)) {
      final next = [...state.customCategories, norm];
      state = state.copyWith(customCategories: next);
      await _repo.setSetting('custom_categories', next.join(','));
    }
  }

  Future<void> setMessageCategory(String messageId, String category) async {
    final norm = category.trim().toLowerCase();
    if (norm.isEmpty) return;
    await addCustomCategory(norm);
    await _repo.setMessageCategory(messageId, norm);
    final updated = state.messages
        .map(
          (m) => m.id == messageId
              ? m.copyWith(category: norm, categoryOverridden: true)
              : m,
        )
        .toList();
    _updateMessages(updated);
  }

  void _updateMessages(List<EmailMessage> updated) {
    EmailMessage? currentSelected = state.selectedMessage;
    if (currentSelected != null) {
      currentSelected = updated
          .where((m) => m.id == currentSelected!.id)
          .firstOrNull;
    }
    state = state.copyWith(
      messages: updated,
      selectedMessage: () => currentSelected,
    );
    _ensureValidSelection();
  }

  void _ensureValidSelection() {
    final filtered = state.filteredMessages;
    if (state.selectedMessage == null ||
        !filtered.any((m) => m.id == state.selectedMessage!.id)) {
      state = state.copyWith(
        selectedMessage: () => filtered.isNotEmpty ? filtered.first : null,
      );
    }
  }
}

final mailProvider = NotifierProvider<MailNotifier, MailState>(
  MailNotifier.new,
);
