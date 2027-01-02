import 'dart:convert';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_account.dart';
import '../../core/models/email_message.dart';
import '../../core/models/receiving_config.dart';
import '../../core/models/sync_status.dart';
import '../../core/notifications/notification_service.dart';
import '../../core/shortcuts/shortcut_registry.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/celestial_motion.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/updates/update_service.dart';
import '../../core/widgets/celestial_popup.dart';
import '../navigation/navigation_provider.dart';
import '../calendar/calendar_provider.dart';
import '../mail/mail_provider.dart';
import '../accounts/account_setup_dialog.dart';
import '../accounts/sync_diagnostics_dialog.dart';
import '../mail/rules_dialog.dart';
import 'appearance_settings_tab.dart';
import 'cleanup_settings_card.dart';
import 'legal_pages.dart';
import 'receiving_sync_settings_card.dart';

enum SettingsTab {
  general,
  appearance,
  mail,
  rules,
  network,
  accounts,
  privacy,
  notifications,
  shortcuts,
  storage,
  backup,
  about,
}

/// Settings View matching Page 30 of the CELESTIAL Mail 96-page design PDF:
/// - Header: 'Settings / Mail' with 'Done' button
/// - Subtitle: 'Make your mail work the way you do.'
/// - Categories: General, Appearance, Mail, Accounts, Privacy & security, Notifications, Keyboard shortcuts, Storage, Backup & restore, AI assistant, About
/// - Cards: READING & SENDING & SYNCHRONIZATION with exact controls
class SettingsView extends ConsumerStatefulWidget {
  const SettingsView({super.key});

  @override
  ConsumerState<SettingsView> createState() => _SettingsViewState();
}

class _SettingsViewState extends ConsumerState<SettingsView> {
  SettingsTab _tab = SettingsTab.general;

  String _readingPane = 'Right';
  String _inboxType = 'Default';
  bool _conversationView = true;
  String _messagePreviews = '2 lines';
  String _replyBehavior = 'Reply';
  String _syncInterval = 'Every 5 minutes';
  String _signature = '';
  int _undoSendSeconds = 10;
  String? _backupStatusMessage;
  String? _storageError;
  Future<StorageUsage>? _storageUsageFuture;
  Future<Map<String, dynamic>>? _storageInfoFuture;
  bool _storageBusy = false;

  final TextEditingController _speedDownloadUrlCtrl = TextEditingController();
  final TextEditingController _speedUploadUrlCtrl = TextEditingController();
  final TextEditingController _customSpeedLimitKBsCtrl =
      TextEditingController();
  final TextEditingController _customMessageLimitCtrl = TextEditingController();
  final TextEditingController _downloadFromDateCtrl = TextEditingController();
  bool _speedTestEnabled = false;
  String? _settingsPersistenceError;

  // Internet Speed & Receiving settings
  String _downloadSpeedLimit = 'Unlimited';
  bool _autoSyncEnabled = true;
  bool _syncOnStartup = true;
  String _downloadMode = 'Download all eligible messages';
  bool _headersOnly = false;
  bool _downloadAttachmentsAuto = true;
  String _maxMessagesPerSync = 'Unlimited';
  bool _pop3LeaveOnServer = true;
  bool _pop3DeleteAfterDownload = false;
  bool _retryFailedDownloads = true;

  // Notification toggles
  bool _notifyNewMail = true;
  bool _notifySyncErrors = true;
  bool _notifySound = true;
  bool _notifyShowPreview = true;
  bool _notifyDndEnabled = false;
  String _notifyDndStart = '22:00';
  String _notifyDndEnd = '07:00';
  Set<String> _notifyDisabledAccounts = {};
  Set<String> _notifyDisabledFolders = {};

  // Privacy toggles
  bool _blockRemoteImages = true;
  String _remoteImagePolicy = 'ask';
  bool _blockTracking = true;
  String _appLockMinutes = 'Off';

  @override
  void initState() {
    super.initState();
    _applyRequestedTab(ref.read(navigationProvider).requestedSettingsTab);
    _loadSettings();
    Future.microtask(() async {
      if (!mounted) return;
      final accounts = ref.read(mailProvider).accounts;
      try {
        await ref
            .read(receivingConfigProvider.notifier)
            .loadAllAccounts(accounts.map((a) => a.id).toList());
      } catch (_) {}
    });
  }

  SettingsTab _tabFromKey(String key) {
    switch (key) {
      case 'general':
        return SettingsTab.general;
      case 'appearance':
        return SettingsTab.appearance;
      case 'accounts':
        return SettingsTab.accounts;
      case 'privacy':
        return SettingsTab.privacy;
      case 'notifications':
        return SettingsTab.notifications;
      case 'shortcuts':
        return SettingsTab.shortcuts;
      case 'storage':
        return SettingsTab.storage;
      case 'backup':
        return SettingsTab.storage;
      case 'about':
        return SettingsTab.about;
      case 'mail':
        return SettingsTab.mail;
      case 'rules':
        return SettingsTab.rules;
      case 'network':
        return SettingsTab.network;
      default:
        return SettingsTab.general;
    }
  }

  void _applyRequestedTab(String key) {
    _tab = _tabFromKey(key);
  }

  static String _formatStorageSize(int bytes) {
    if (bytes < 1024) return '$bytes B';
    const units = ['KB', 'MB', 'GB', 'TB'];
    var value = bytes / 1024;
    var unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit++;
    }
    return '${value.toStringAsFixed(1)} ${units[unit]}';
  }

  Future<void> _openStorageFolder() async {
    try {
      await NativeMailService.instance.openStorageFolder();
    } catch (e) {
      if (mounted) {
        setState(
          () => _backupStatusMessage = 'Could not open storage folder: $e',
        );
      }
    }
  }

  Future<void> _reloadAppAfterStorageSwitch() async {
    await ref.read(mailProvider.notifier).loadPersistedData();
    await ref.read(calendarProvider.notifier).initialize();
    await ref.read(themeSettingsProvider.notifier).reloadPersistedSettings();
  }

  void _refreshStorageUi() {
    if (!mounted) return;
    setState(() {
      _storageUsageFuture = null;
      _storageInfoFuture = null;
    });
  }

  Future<void> _openCstStorage() async {
    final repo = ref.read(mailRepositoryProvider);
    final path = await repo.pickCstFile(
      title: 'Open existing .cst storage container',
    );
    if (path == null || path.trim().isEmpty || !mounted) return;

    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final info = await repo.openCstStore(path);
      await _reloadAppAfterStorageSwitch();
      if (!mounted) return;
      setState(() {
        _storageUsageFuture = null;
        _storageInfoFuture = Future.value(info);
        _backupStatusMessage =
            'Opened verified .cst v${info['format_version']} storage (${info['message_count']} msgs, ${info['unique_blob_count']} unique blobs) at ${info['active_cst_path']}.';
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'Could not open .cst store: $e';
          _backupStatusMessage = _storageError;
        });
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _createDatabaseBackup() async {
    final repo = ref.read(mailRepositoryProvider);
    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final summary = await repo.backupCstStore();
      if (mounted) {
        _refreshStorageUi();
        setState(
          () => _backupStatusMessage =
              'Verified encrypted .cst backup saved to ${summary['path']} '
              '(${summary['message_count']} msgs, ${summary['unique_blob_count']} blobs, sha256=${summary['payload_sha256']}).',
        );
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'CST backup failed: $e';
          _backupStatusMessage = _storageError;
        });
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _changeStorageLocation() async {
    final repo = ref.read(mailRepositoryProvider);
    final pathController = TextEditingController();
    final destination = await showDialog<String>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Select active storage location'),
        content: SizedBox(
          width: 480,
          child: Row(
            children: [
              Expanded(
                child: TextField(
                  controller: pathController,
                  autofocus: true,
                  decoration: const InputDecoration(
                    labelText: 'Destination storage directory',
                    hintText: r'C:\Users\You\Documents\CELESTIAL Mail',
                  ),
                ),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: () async {
                  final picked = await repo.pickStorageDirectory();
                  if (picked != null && picked.trim().isNotEmpty) {
                    pathController.text = picked.trim();
                  }
                },
                icon: const Icon(Icons.folder_open_outlined, size: 16),
                label: const Text('Browse'),
              ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialogContext),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () =>
                Navigator.pop(dialogContext, pathController.text.trim()),
            child: const Text('Activate Location'),
          ),
        ],
      ),
    );
    pathController.dispose();
    if (destination == null || destination.trim().isEmpty || !mounted) return;

    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final newRoot = await NativeMailService.instance.migrateStorage(
        destination,
      );
      if (!mounted) return;
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (dialogContext) => PopScope(
          canPop: false,
          child: AlertDialog(
            title: const Text('Storage moved safely'),
            content: Text(
              'Your database and attachments were copied and verified at "$newRoot". '
              'The original data was retained. Restart CELESTIAL Mail now to use the new location.',
            ),
            actions: [
              FilledButton(
                onPressed: () async {
                  try {
                    await Process.start(
                      Platform.resolvedExecutable,
                      Platform.executableArguments,
                      mode: ProcessStartMode.detached,
                    );
                    exit(0);
                  } catch (e) {
                    if (mounted) {
                      setState(() {
                        _backupStatusMessage =
                            'Storage was copied, but automatic restart failed. Close and reopen the app before continuing: $e';
                      });
                    }
                    if (dialogContext.mounted) Navigator.pop(dialogContext);
                  }
                },
                child: const Text('Restart now'),
              ),
            ],
          ),
        ),
      );
    } catch (e) {
      if (mounted) {
        setState(() => _backupStatusMessage = 'Storage migration failed: $e');
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  @override
  void dispose() {
    _speedDownloadUrlCtrl.dispose();
    _speedUploadUrlCtrl.dispose();
    _customSpeedLimitKBsCtrl.dispose();
    _customMessageLimitCtrl.dispose();
    _downloadFromDateCtrl.dispose();
    super.dispose();
  }

  static String _speedLabelFromBytes(int bytesPerSec) {
    switch (bytesPerSec) {
      case 0:
        return 'Unlimited';
      case 262144:
        return '256 KB/s';
      case 524288:
        return '512 KB/s';
      case 1048576:
        return '1 MB/s';
      case 2097152:
        return '2 MB/s';
      case 5242880:
        return '5 MB/s';
      default:
        return 'Custom';
    }
  }

  static int? _speedBytesFromLabel(String label) {
    switch (label) {
      case 'Unlimited':
        return 0;
      case '256 KB/s':
        return 262144;
      case '512 KB/s':
        return 524288;
      case '1 MB/s':
        return 1048576;
      case '2 MB/s':
        return 2097152;
      case '5 MB/s':
        return 5242880;
      default:
        return null;
    }
  }

  static String _msgLimitLabelFromCount(int count) {
    switch (count) {
      case 0:
        return 'Unlimited';
      case 100:
        return '100';
      case 250:
        return '250';
      case 500:
        return '500';
      case 1000:
        return '1,000';
      default:
        return 'Custom';
    }
  }

  static int? _msgLimitCountFromLabel(String label) {
    switch (label) {
      case 'Unlimited':
        return 0;
      case '100':
        return 100;
      case '250':
        return 250;
      case '500':
        return 500;
      case '1,000':
        return 1000;
      default:
        return null;
    }
  }

  static String _downloadModeLabel(String raw) {
    switch (raw) {
      case 'new_only':
        return 'Download only new messages';
      case 'from_date':
        return 'Download messages from date';
      case 'all':
      default:
        return 'Download all eligible messages';
    }
  }

  static String _downloadModeKey(String label) {
    switch (label) {
      case 'Download only new messages':
        return 'new_only';
      case 'Download messages from date':
        return 'from_date';
      case 'Download all eligible messages':
      default:
        return 'all';
    }
  }

  Future<void> _loadSettings() async {
    try {
      final s = await ref.read(mailRepositoryProvider).getSettings();
      if (mounted) {
        setState(() {
          _settingsPersistenceError = null;
          if (s.containsKey('reading_pane')) _readingPane = s['reading_pane']!;
          if (s.containsKey('inbox_type')) _inboxType = s['inbox_type']!;
          if (s.containsKey('conversation_view')) {
            _conversationView = s['conversation_view'] == 'true';
          }
          if (s.containsKey('message_previews')) {
            _messagePreviews = s['message_previews']!;
          }
          if (s.containsKey('reply_behavior')) {
            _replyBehavior = s['reply_behavior']!;
          }
          if (s.containsKey('sync_interval')) {
            _syncInterval = s['sync_interval']!;
          }
          if (s.containsKey('signature')) _signature = s['signature']!;
          if (s.containsKey('undo_send_seconds')) {
            _undoSendSeconds = int.tryParse(s['undo_send_seconds']!) ?? 10;
          }
          if (s.containsKey('block_remote_images')) {
            _blockRemoteImages = s['block_remote_images'] == 'true';
          }
          if (s.containsKey('remote_image_policy')) {
            _remoteImagePolicy = s['remote_image_policy']!;
          }
          if (s.containsKey('block_tracking')) {
            _blockTracking = s['block_tracking'] == 'true';
          }
          if (s.containsKey('app_lock_timeout_minutes')) {
            _appLockMinutes = s['app_lock_timeout_minutes']!;
          }
          if (s.containsKey('speed_test_enabled')) {
            _speedTestEnabled = s['speed_test_enabled'] == 'true';
          }
          if (s.containsKey('speed_test_download_url')) {
            _speedDownloadUrlCtrl.text = s['speed_test_download_url']!;
          }
          if (s.containsKey('speed_test_upload_url')) {
            _speedUploadUrlCtrl.text = s['speed_test_upload_url']!;
          }
          if (s.containsKey('download_speed_limit')) {
            final bytes = int.tryParse(s['download_speed_limit']!) ?? 0;
            _downloadSpeedLimit = _speedLabelFromBytes(bytes);
            if (_downloadSpeedLimit == 'Custom' && bytes > 0) {
              _customSpeedLimitKBsCtrl.text = (bytes / 1024).round().toString();
            }
          }
          if (s.containsKey('auto_sync_enabled')) {
            _autoSyncEnabled = s['auto_sync_enabled'] != 'false';
          }
          if (s.containsKey('sync_on_startup')) {
            _syncOnStartup = s['sync_on_startup'] != 'false';
          }
          if (s.containsKey('download_mode')) {
            _downloadMode = _downloadModeLabel(s['download_mode']!);
          }
          if (s.containsKey('download_from_date')) {
            _downloadFromDateCtrl.text = s['download_from_date']!;
          }
          if (s.containsKey('headers_only')) {
            _headersOnly = s['headers_only'] == 'true';
          }
          if (s.containsKey('download_attachments_auto')) {
            _downloadAttachmentsAuto =
                s['download_attachments_auto'] != 'false';
          }
          if (s.containsKey('max_messages_per_sync')) {
            final count = int.tryParse(s['max_messages_per_sync']!) ?? 0;
            _maxMessagesPerSync = _msgLimitLabelFromCount(count);
            if (_maxMessagesPerSync == 'Custom' && count > 0) {
              _customMessageLimitCtrl.text = count.toString();
            }
          }
          if (s.containsKey('pop3_leave_on_server')) {
            _pop3LeaveOnServer = s['pop3_leave_on_server'] != 'false';
          }
          if (s.containsKey('pop3_delete_after_download')) {
            _pop3DeleteAfterDownload =
                s['pop3_delete_after_download'] == 'true';
          }
          if (s.containsKey('retry_failed_downloads')) {
            _retryFailedDownloads = s['retry_failed_downloads'] != 'false';
          }
          if (s.containsKey('notify_new_mail')) {
            _notifyNewMail = s['notify_new_mail'] != 'false';
          }
          if (s.containsKey('notify_sync_errors')) {
            _notifySyncErrors = s['notify_sync_errors'] != 'false';
          }
          if (s.containsKey('notify_sound')) {
            _notifySound = s['notify_sound'] != 'false';
          }
          final nPrefs = NotificationPreferences.fromSettingsMap(s);
          _notifyShowPreview = nPrefs.showPreview;
          _notifyDndEnabled = nPrefs.dndEnabled;
          _notifyDndStart = nPrefs.dndStart;
          _notifyDndEnd = nPrefs.dndEnd;
          _notifyDisabledAccounts = Set<String>.from(nPrefs.disabledAccountIds);
          _notifyDisabledFolders = Set<String>.from(nPrefs.disabledFolderIds);
        });
      }
    } catch (e) {
      debugPrint('[SettingsView] Failed to load settings: $e');
      if (mounted) {
        setState(() {
          _settingsPersistenceError = 'Failed to load settings from storage: $e';
        });
      }
    }
  }

  Future<bool> _updateSetting(String key, String val) async {
    try {
      await ref.read(mailRepositoryProvider).setSetting(key, val);
      ref.read(mailProvider.notifier).applyMailSetting(key, val);
      if (mounted && _settingsPersistenceError != null) {
        setState(() => _settingsPersistenceError = null);
      }
      return true;
    } catch (e) {
      debugPrint('[SettingsView] Failed to save setting "$key": $e');
      if (mounted) {
        setState(() {
          _settingsPersistenceError = 'Failed to save "$key": $e';
        });
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            backgroundColor: Colors.redAccent,
            content: Text('Failed to save setting "$key": $e'),
          ),
        );
      }
      return false;
    }
  }

  Color _accountStatusColor(EmailAccount account) {
    if (account.syncState.isError ||
        !account.hasCredentials ||
        account.syncState == SyncConnectionState.offline) {
      return Colors.redAccent;
    }
    if (!account.autoSyncEnabled ||
        !account.isActive ||
        account.syncState == SyncConnectionState.syncPaused ||
        account.syncState == SyncConnectionState.notConnected) {
      return Colors.grey;
    }
    if (account.syncState == SyncConnectionState.upToDate) {
      return Colors.green;
    }
    return Colors.amber;
  }

  String _formatAccountSyncTime(DateTime? time) {
    if (time == null) return 'Never synchronized';
    return time.toLocal().toString().substring(0, 16);
  }

  Future<void> _confirmRemoveAccount(EmailAccount account) async {
    final shouldRemove = await showDialog<bool>(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.65),
      builder: (dialogContext) => AlertDialog(
        backgroundColor: CelestialThemePalette.of(dialogContext).surface,
        title: const Text('Remove email account?'),
        content: Text(
          'Removing ${account.emailAddress} will delete its locally stored messages, folders, and attachments from this device. This cannot be undone. Cancel to keep all local mail data.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: FilledButton.styleFrom(backgroundColor: Colors.redAccent),
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: const Text('Remove Account and Local Mail'),
          ),
        ],
      ),
    );
    if (shouldRemove != true || !mounted) return;
    try {
      await ref.read(mailProvider.notifier).removeAccount(account.id);
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              '${account.emailAddress} and its local mail were removed.',
            ),
          ),
        );
      }
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            backgroundColor: Colors.redAccent,
            content: Text('Could not remove account: $error'),
          ),
        );
      }
    }
  }

  void _showAccountDiagnostics(EmailAccount account) {
    showDialog<void>(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.65),
      builder: (_) => SyncDiagnosticsDialog(
        accounts: [account],
        initialAccountId: account.id,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    ref.listen<String>(
      navigationProvider.select((s) => s.requestedSettingsTab),
      (prev, next) {
        if (prev != next && mounted) {
          setState(() => _tab = _tabFromKey(next));
        }
      },
    );
    final palette = CelestialThemePalette.of(context);
    final themeSettings = ref.watch(themeSettingsProvider);

    return Container(
      color: themeSettings.panelColor(
        palette,
        palette.content,
        showWallpaperInArea: themeSettings.showInSettings,
      ),
      padding: const EdgeInsets.fromLTRB(36, 24, 36, 24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // 1. Header Row: 'Settings / Mail' + 'Done'
          Row(
            children: [
              Text(
                'Settings / ${_getTabTitle(_tab)}',
                style: TextStyle(
                  color: palette.text,
                  fontSize: 24,
                  fontWeight: FontWeight.w700,
                  letterSpacing: -0.3,
                ),
              ),
              const Spacer(),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: () {
                    ref
                        .read(navigationProvider.notifier)
                        .setSection(NavSection.mail);
                  },
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 22,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: palette.accent,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: Text(
                      'Done',
                      style: TextStyle(
                        color: palette.actionText,
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),

          const SizedBox(height: 6),

          Text(
            _getTabSubtitle(_tab),
            style: TextStyle(color: palette.muted, fontSize: 13),
          ),

          const SizedBox(height: 24),

          if (_settingsPersistenceError != null ||
              themeSettings.persistenceError != null) ...[
            Container(
              width: double.infinity,
              margin: const EdgeInsets.only(bottom: 16),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
              decoration: BoxDecoration(
                color: Colors.redAccent.withValues(alpha: 0.12),
                borderRadius: BorderRadius.circular(8),
                border: Border.all(
                  color: Colors.redAccent.withValues(alpha: 0.4),
                ),
              ),
              child: Text(
                _settingsPersistenceError ??
                    themeSettings.persistenceError ??
                    '',
                style: const TextStyle(color: Colors.redAccent, fontSize: 12),
              ),
            ),
          ],

          // 2. Main Two-Column Settings Layout
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // Left Categories List (Width: 200px)
                SizedBox(
                  width: 200,
                  child: SingleChildScrollView(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _SettingsCategoryLabel('PREFERENCES', palette: palette),
                        _CategoryItem(
                          label: 'General',
                          isSelected: _tab == SettingsTab.general,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.general),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Appearance',
                          isSelected: _tab == SettingsTab.appearance,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.appearance),
                          palette: palette,
                        ),
                        _SettingsCategoryLabel('MAIL', palette: palette),
                        _CategoryItem(
                          label: 'Mail',
                          isSelected: _tab == SettingsTab.mail,
                          onTap: () => setState(() => _tab = SettingsTab.mail),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Network',
                          isSelected: _tab == SettingsTab.network,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.network),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Accounts',
                          isSelected: _tab == SettingsTab.accounts,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.accounts),
                          palette: palette,
                        ),
                        _SettingsCategoryLabel('RULE MAKER', palette: palette),
                        _CategoryItem(
                          label: 'Filters & Rules',
                          isSelected: _tab == SettingsTab.rules,
                          onTap: () => setState(() => _tab = SettingsTab.rules),
                          palette: palette,
                        ),
                        _SettingsCategoryLabel('APP', palette: palette),
                        _CategoryItem(
                          label: 'Privacy & security',
                          isSelected: _tab == SettingsTab.privacy,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.privacy),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Notifications',
                          isSelected: _tab == SettingsTab.notifications,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.notifications),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Keyboard shortcuts',
                          isSelected: _tab == SettingsTab.shortcuts,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.shortcuts),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Storage & backup',
                          isSelected:
                              _tab == SettingsTab.storage ||
                              _tab == SettingsTab.backup,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.storage),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'About',
                          isSelected: _tab == SettingsTab.about,
                          onTap: () => setState(() => _tab = SettingsTab.about),
                          palette: palette,
                        ),
                      ],
                    ),
                  ),
                ),

                const SizedBox(width: 32),

                // Right Panel Content
                Expanded(
                  child: SingleChildScrollView(
                    child: CelestialPageTransition(
                      transitionKey: _tab,
                      child: _buildRightPanel(palette, themeSettings),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildRightPanel(
    CelestialThemePalette palette,
    ThemeSettings themeSettings,
  ) {
    switch (_tab) {
      case SettingsTab.mail:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            // READING Card
            _SettingsCard(
              title: 'READING',
              palette: palette,
              children: [
                _SettingsDropdownRow(
                  title: 'Reading pane',
                  subtitle: 'Resizable, minimum 520 px on the right',
                  value: _readingPane,
                  items: const ['Right', 'Bottom', 'Hidden'],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _readingPane = val);
                      _updateSetting('reading_pane', val);
                    }
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Inbox type',
                  subtitle: 'Ordering within an inbox',
                  value: _inboxType,
                  items: const ['Default', 'Unread first', 'Starred first'],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _inboxType = val);
                      _updateSetting('inbox_type', val);
                      ref.read(mailProvider.notifier).setInboxType(val);
                    }
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Conversation view',
                  subtitle: 'Group messages by conversation',
                  isOn: _conversationView,
                  onToggle: () {
                    final next = !_conversationView;
                    setState(() => _conversationView = next);
                    _updateSetting('conversation_view', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Message previews',
                  subtitle: 'Preview lines in the message list',
                  value: _messagePreviews,
                  items: const ['1 line', '2 lines', '3 lines', 'None'],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _messagePreviews = val);
                      _updateSetting('message_previews', val);
                    }
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Default reply behavior',
                  subtitle: 'Use Reply unless explicitly changed',
                  value: _replyBehavior,
                  items: const ['Reply', 'Reply all'],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _replyBehavior = val);
                      _updateSetting('reply_behavior', val);
                    }
                  },
                  palette: palette,
                ),
              ],
            ),

            const SizedBox(height: 20),

            // SENDING & SYNCHRONIZATION Card
            _SettingsCard(
              title: 'SENDING & SYNCHRONIZATION',
              palette: palette,
              children: [
                _SettingsActionRow(
                  title: 'Signature',
                  subtitle: _signature.trim().isEmpty
                      ? 'No signature configured'
                      : _signature.trim(),
                  btnLabel: 'Edit signature',
                  onTap: () => _showEditSignatureDialog(context),
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsActionRow(
                  title: 'Sending preferences',
                  subtitle: _undoSendSeconds == 0
                      ? 'Send immediately (Undo disabled)'
                      : 'Undo send · $_undoSendSeconds seconds',
                  btnLabel: 'Configure',
                  onTap: () => _showSendingPreferencesDialog(context),
                  palette: palette,
                ),
              ],
            ),

            const SizedBox(height: 20),

            // RECEIVING & SYNC PERFORMANCE Card
            const ReceivingSyncSettingsCard(),

            const SizedBox(height: 20),

            Text(
              'Changes are saved on this device. Provider-specific preferences may require a sync.',
              style: TextStyle(color: palette.muted, fontSize: 11.5),
            ),
          ],
        );

      case SettingsTab.rules:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _SettingsCard(
              title: 'FILTERS & AUTOMATIC RULES',
              palette: palette,
              children: const [RulesManagementPanel()],
            ),
          ],
        );
      case SettingsTab.network:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            // RECEIVING Card
            _SettingsCard(
              title: 'RECEIVING',
              palette: palette,
              children: [
                Text(
                  'AUTOMATIC RECEIVING',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 0.8,
                  ),
                ),
                const SizedBox(height: 10),
                _SettingsToggleRow(
                  title: 'Enable automatic mail synchronization',
                  subtitle: 'Periodically check for new mail without overlapping active syncs',
                  isOn: _autoSyncEnabled,
                  onToggle: () {
                    final next = !_autoSyncEnabled;
                    setState(() => _autoSyncEnabled = next);
                    _updateSetting('auto_sync_enabled', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Synchronization interval',
                  subtitle:
                      'Global default for all accounts without a custom override',
                  value: ref.watch(receivingConfigProvider).isLoaded
                      ? ref
                            .watch(receivingConfigProvider)
                            .globalConfig
                            .frequency
                            .label
                      : _syncInterval,
                  items: [
                    for (final f in ReceivingFrequency.values) f.label,
                  ],
                  onChanged: (val) async {
                    if (val == null) return;
                    final freq = ReceivingFrequency.fromLabel(val);
                    setState(() => _syncInterval = freq.label);
                    try {
                      await ref
                          .read(receivingConfigProvider.notifier)
                          .setGlobalFrequency(freq);
                    } catch (_) {
                      await _updateSetting('sync_interval', freq.label);
                    }
                    ref
                        .read(mailProvider.notifier)
                        .applyMailSetting('sync_interval', freq.label);
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Synchronize when application starts',
                  subtitle: 'Automatically run Send & Receive on startup',
                  isOn: _syncOnStartup,
                  onToggle: () {
                    final next = !_syncOnStartup;
                    setState(() => _syncOnStartup = next);
                    _updateSetting('sync_on_startup', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsActionRow(
                  title: 'Manual synchronization',
                  subtitle:
                      'Run an immediate Send & Receive across active accounts',
                  btnLabel: 'Send & Receive',
                  onTap: () {
                    ref.read(mailProvider.notifier).triggerSendReceive();
                  },
                  palette: palette,
                ),
                const Divider(height: 28),
                Text(
                  'MESSAGE DOWNLOAD BEHAVIOR',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 0.8,
                  ),
                ),
                const SizedBox(height: 10),
                _SettingsDropdownRow(
                  title: 'Download mode',
                  subtitle: 'Choose which eligible messages are retrieved',
                  value: _downloadMode,
                  items: const [
                    'Download all eligible messages',
                    'Download only new messages',
                    'Download messages from date',
                  ],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _downloadMode = val);
                      _updateSetting('download_mode', _downloadModeKey(val));
                    }
                  },
                  palette: palette,
                ),
                if (_downloadMode == 'Download messages from date') ...[
                  const SizedBox(height: 10),
                  _SettingsTextInputRow(
                    label: 'Download messages since date (YYYY-MM-DD, IMAP)',
                    hintText: '2026-01-01',
                    controller: _downloadFromDateCtrl,
                    onSave: () {
                      _updateSetting(
                        'download_from_date',
                        _downloadFromDateCtrl.text.trim(),
                      );
                      ScaffoldMessenger.of(context).showSnackBar(
                        const SnackBar(
                          content: Text('Saved download start date'),
                        ),
                      );
                    },
                    palette: palette,
                  ),
                ],
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Download message headers first (IMAP)',
                  subtitle: 'Headers-only fetches sender, subject, and date first; disabling downloads full message content immediately.',
                  isOn: _headersOnly,
                  onToggle: () {
                    final next = !_headersOnly;
                    setState(() => _headersOnly = next);
                    _updateSetting('headers_only', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Download attachments automatically',
                  subtitle: 'When disabled, attachments are downloaded only when you open them.',
                  isOn: _downloadAttachmentsAuto,
                  onToggle: () {
                    final next = !_downloadAttachmentsAuto;
                    setState(() => _downloadAttachmentsAuto = next);
                    _updateSetting(
                      'download_attachments_auto',
                      next.toString(),
                    );
                  },
                  palette: palette,
                ),
                const Divider(height: 28),
                Text(
                  'MESSAGE LIMITS',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 0.8,
                  ),
                ),
                const SizedBox(height: 10),
                _SettingsDropdownRow(
                  title: 'Maximum messages per synchronization',
                  subtitle: 'When set to Unlimited, the engine downloads all eligible messages. When a finite limit is set, remaining messages will be indicated after synchronization.',
                  value: _maxMessagesPerSync,
                  items: const [
                    'Unlimited',
                    '100',
                    '250',
                    '500',
                    '1,000',
                    'Custom',
                  ],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _maxMessagesPerSync = val);
                      final count = _msgLimitCountFromLabel(val);
                      if (count != null) {
                        _updateSetting(
                          'max_messages_per_sync',
                          count.toString(),
                        );
                      }
                    }
                  },
                  palette: palette,
                ),
                if (_maxMessagesPerSync == 'Custom') ...[
                  const SizedBox(height: 10),
                  _SettingsTextInputRow(
                    label: 'Custom message limit per sync',
                    hintText: 'e.g. 2000',
                    controller: _customMessageLimitCtrl,
                    onSave: () async {
                      final parsed = int.tryParse(
                        _customMessageLimitCtrl.text.trim(),
                      );
                      if (parsed != null && parsed >= 0) {
                        final messenger = ScaffoldMessenger.of(context);
                        final ok = await _updateSetting(
                          'max_messages_per_sync',
                          parsed.toString(),
                        );
                        if (ok && mounted) {
                          messenger.showSnackBar(
                            SnackBar(
                              content: Text('Saved message limit: $parsed'),
                            ),
                          );
                        }
                      }
                    },
                    palette: palette,
                  ),
                ],
                const Divider(height: 28),
                Text(
                  'POP3-SPECIFIC SETTINGS',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 0.8,
                  ),
                ),
                const SizedBox(height: 10),
                _SettingsToggleRow(
                  title: 'Keep a copy on the server',
                  subtitle: 'Retain downloaded messages on the POP3 server',
                  isOn: _pop3LeaveOnServer,
                  onToggle: () {
                    final next = !_pop3LeaveOnServer;
                    setState(() {
                      _pop3LeaveOnServer = next;
                      if (next && _pop3DeleteAfterDownload) {
                        _pop3DeleteAfterDownload = false;
                        _updateSetting('pop3_delete_after_download', 'false');
                      }
                    });
                    _updateSetting('pop3_leave_on_server', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Delete from server after successful download',
                  subtitle: 'Issues POP3 DELE only after messages are safely saved to SQLite',
                  isOn: _pop3DeleteAfterDownload,
                  onToggle: () {
                    final next = !_pop3DeleteAfterDownload;
                    setState(() {
                      _pop3DeleteAfterDownload = next;
                      if (next && _pop3LeaveOnServer) {
                        _pop3LeaveOnServer = false;
                        _updateSetting('pop3_leave_on_server', 'false');
                      }
                    });
                    _updateSetting(
                      'pop3_delete_after_download',
                      next.toString(),
                    );
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Retry failed downloads',
                  subtitle: 'Automatically retry individual message downloads that fail transiently',
                  isOn: _retryFailedDownloads,
                  onToggle: () {
                    final next = !_retryFailedDownloads;
                    setState(() => _retryFailedDownloads = next);
                    _updateSetting('retry_failed_downloads', next.toString());
                  },
                  palette: palette,
                ),
                const SizedBox(height: 10),
                Text(
                  'POP3 does not support IMAP-style folder synchronization or reliable server-side read/unread state. UIDL-based duplicate prevention is always enabled.',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11.5,
                    height: 1.4,
                  ),
                ),
              ],
            ),

            const SizedBox(height: 20),

            // INTERNET SPEED & PERFORMANCE Card
            _SettingsCard(
              title: 'INTERNET SPEED & PERFORMANCE',
              palette: palette,
              children: [
                _SettingsDropdownRow(
                  title: 'Download speed limit',
                  subtitle: 'Controls CELESTIAL Mail\'s email download throughput. This does not limit your entire internet connection speed.',
                  value: _downloadSpeedLimit,
                  items: const [
                    'Unlimited',
                    '256 KB/s',
                    '512 KB/s',
                    '1 MB/s',
                    '2 MB/s',
                    '5 MB/s',
                    'Custom',
                  ],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _downloadSpeedLimit = val);
                      final bytes = _speedBytesFromLabel(val);
                      if (bytes != null) {
                        _updateSetting(
                          'download_speed_limit',
                          bytes.toString(),
                        );
                        ref
                            .read(mailProvider.notifier)
                            .setDownloadSpeedLimit(bytes);
                      }
                    }
                  },
                  palette: palette,
                ),
                if (_downloadSpeedLimit == 'Custom') ...[
                  const SizedBox(height: 10),
                  _SettingsTextInputRow(
                    label: 'Custom download speed limit (KB/s)',
                    hintText: 'e.g. 1500',
                    controller: _customSpeedLimitKBsCtrl,
                    onSave: () async {
                      final kbs = int.tryParse(
                        _customSpeedLimitKBsCtrl.text.trim(),
                      );
                      if (kbs != null && kbs >= 0) {
                        final messenger = ScaffoldMessenger.of(context);
                        final bytes = kbs * 1024;
                        final ok = await _updateSetting(
                          'download_speed_limit',
                          bytes.toString(),
                        );
                        await ref
                            .read(mailProvider.notifier)
                            .setDownloadSpeedLimit(bytes);
                        if (ok && mounted) {
                          messenger.showSnackBar(
                            SnackBar(
                              content: Text(
                                'Applied download speed limit: $kbs KB/s',
                              ),
                            ),
                          );
                        }
                      }
                    },
                    palette: palette,
                  ),
                ],
                const Divider(height: 24),
                Consumer(
                  builder: (context, ref, _) {
                    final mailState = ref.watch(mailProvider);
                    final p = mailState.syncProgress;
                    return Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'LIVE SPEED MONITORING (ACTUAL MEASUREMENTS)',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 0.8,
                          ),
                        ),
                        const SizedBox(height: 10),
                        Wrap(
                          spacing: 24,
                          runSpacing: 10,
                          children: [
                            _LiveStatBadge(
                              label: 'Current speed',
                              value: SyncProgressSnapshot.formatThroughput(
                                p.currentBytesPerSec,
                              ),
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Average speed',
                              value: SyncProgressSnapshot.formatThroughput(
                                p.averageBytesPerSec,
                              ),
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Total received',
                              value: SyncProgressSnapshot.formatBytes(
                                p.totalBytesDownloaded,
                              ),
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Elapsed time',
                              value: SyncProgressSnapshot.formatDurationClock(
                                p.elapsedMs,
                              ),
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Estimated remaining',
                              value: p.estimatedRemainingMs != null
                                  ? SyncProgressSnapshot.formatDurationClock(
                                      p.estimatedRemainingMs!,
                                    )
                                  : '--:--',
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Connection status',
                              value: mailState.isSyncing
                                  ? p.connectionStatus
                                  : mailState.syncConnectionState.label,
                              palette: palette,
                            ),
                            _LiveStatBadge(
                              label: 'Active limit',
                              value: p.downloadSpeedLimitBytesPerSec > 0
                                  ? SyncProgressSnapshot.formatThroughput(
                                      p.downloadSpeedLimitBytesPerSec
                                          .toDouble(),
                                    )
                                  : 'Unlimited',
                              palette: palette,
                            ),
                          ],
                        ),
                      ],
                    );
                  },
                ),
              ],
            ),

            const SizedBox(height: 20),

            _SettingsCard(
              title: 'NETWORK SPEED MONITOR (CONTROLLED ENDPOINT)',
              palette: palette,
              children: [
                _SettingsToggleRow(
                  title: 'Enable controlled internet speed test',
                  subtitle: 'Measures actual Mbps against an explicit endpoint instead of adapter link rate or mail traffic.',
                  isOn: _speedTestEnabled,
                  onToggle: () {
                    final next = !_speedTestEnabled;
                    setState(() => _speedTestEnabled = next);
                    _updateSetting('speed_test_enabled', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsTextInputRow(
                  label: 'Controlled Download Test URL (HTTP/HTTPS)',
                  hintText: 'https://speed.example.org/payload.bin',
                  controller: _speedDownloadUrlCtrl,
                  onSave: () {
                    _updateSetting(
                      'speed_test_download_url',
                      _speedDownloadUrlCtrl.text.trim(),
                    );
                    ScaffoldMessenger.of(context).showSnackBar(
                      const SnackBar(
                        content: Text('Saved download speed test endpoint'),
                      ),
                    );
                  },
                  palette: palette,
                ),
                const SizedBox(height: 10),
                _SettingsTextInputRow(
                  label: 'Controlled Upload Test URL (Optional)',
                  hintText: 'https://speed.example.org/upload',
                  controller: _speedUploadUrlCtrl,
                  onSave: () {
                    _updateSetting(
                      'speed_test_upload_url',
                      _speedUploadUrlCtrl.text.trim(),
                    );
                    ScaffoldMessenger.of(context).showSnackBar(
                      const SnackBar(
                        content: Text('Saved upload speed test endpoint'),
                      ),
                    );
                  },
                  palette: palette,
                ),
              ],
            ),

            const SizedBox(height: 20),

            Text(
              'Network limits and sync preferences are saved on this device.',
              style: TextStyle(color: palette.muted, fontSize: 11.5),
            ),
          ],
        );

      case SettingsTab.appearance:
        return AppearanceSettingsTab(palette: palette);

      case SettingsTab.privacy:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _SettingsCard(
              title: 'PRIVACY & SECURITY SHIELD',
              palette: palette,
              children: [
                _SettingsToggleRow(
                  title: 'Block remote images',
                  subtitle:
                      'Prevents senders from tracking when you open emails.',
                  isOn: _blockRemoteImages,
                  onToggle: () async {
                    final next = !_blockRemoteImages;
                    final policy = next ? 'ask' : 'always';
                    setState(() {
                      _blockRemoteImages = next;
                      _remoteImagePolicy = policy;
                    });
                    final policySaved = await _updateSetting(
                      'remote_image_policy',
                      policy,
                    );
                    if (!policySaved) return;
                    await _updateSetting(
                      'block_remote_images',
                      next.toString(),
                    );
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Remote image download policy',
                  subtitle: 'Choose whether to always download, ask per message, or never download remote images.',
                  value: _remoteImagePolicy == 'always'
                      ? 'Always download'
                      : (_remoteImagePolicy == 'never'
                            ? 'Never'
                            : 'Ask per message'),
                  items: const ['Ask per message', 'Always download', 'Never'],
                  onChanged: (val) async {
                    if (val == null) return;
                    final code = val == 'Always download'
                        ? 'always'
                        : (val == 'Never' ? 'never' : 'ask');
                    setState(() {
                      _remoteImagePolicy = code;
                      _blockRemoteImages = code != 'always';
                    });
                    await _updateSetting('remote_image_policy', code);
                    await _updateSetting(
                      'block_remote_images',
                      (code != 'always').toString(),
                    );
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Block tracking pixels',
                  subtitle:
                      'Strips known 1x1 marketing beacons from message bodies.',
                  isOn: _blockTracking,
                  onToggle: () {
                    final next = !_blockTracking;
                    setState(() => _blockTracking = next);
                    _updateSetting('block_tracking', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                Text(
                  'Local database storage',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 13.5,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 5),
                Text(
                  'Mail data, attachments, and metadata are persisted locally in encrypted .cst (Celestial Storage Technology) containers with an in-memory runtime index. Passwords and optional OAuth tokens are stored separately in Windows Credential Manager (DPAPI).',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 12,
                    height: 1.45,
                  ),
                ),
                const SizedBox(height: 14),
                Align(
                  alignment: Alignment.centerLeft,
                  child: OutlinedButton.icon(
                    onPressed: _showPrivacyPolicyDialog,
                    icon: const Icon(Icons.policy_outlined, size: 16),
                    label: const Text('View Privacy Policy'),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            _SettingsCard(
              title: 'ENCRYPTION LAYERS & APPLICATION LOCK',
              palette: palette,
              children: [
                Text(
                  '• Encryption at Rest: .cst v1 containers use ChaCha20-Poly1305 AEAD with HKDF-SHA256; credentials and .cst master keys are stored in Windows Credential Manager (DPAPI).\n'
                  '• Transport Encryption: IMAP, POP3, and SMTP use TLS 1.2+ / STARTTLS with system certificate validation.\n'
                  '• End-to-End Encryption: Optional OpenPGP & S/MIME key management is kept strictly separate from rest and transport layers.',
                  style: TextStyle(
                    color: palette.textSecondary,
                    fontSize: 12,
                    height: 1.5,
                  ),
                ),
                const Divider(height: 24),
                _SettingsDropdownRow(
                  title: 'Automatic application lock timeout',
                  subtitle:
                      'Automatically lock Celestial Mail after idle inactivity.',
                  value: const ['Off', '1 min', '5 min', '15 min', '30 min']
                          .contains(_appLockMinutes)
                      ? _appLockMinutes
                      : 'Off',
                  items: const ['Off', '1 min', '5 min', '15 min', '30 min'],
                  onChanged: (val) async {
                    if (val == null) return;
                    setState(() => _appLockMinutes = val);
                    await _updateSetting('app_lock_timeout_minutes', val);
                  },
                  palette: palette,
                ),
              ],
            ),
          ],
        );

      case SettingsTab.accounts:
        final mailState = ref.watch(mailProvider);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _SettingsCard(
              title: 'CONNECTED ACCOUNTS',
              palette: palette,
              children: [
                if (mailState.accounts.isEmpty)
                  Padding(
                    padding: const EdgeInsets.symmetric(vertical: 16),
                    child: Center(
                      child: Text(
                        'No email accounts connected yet.',
                        style: TextStyle(
                          color: palette.muted,
                          fontSize: 13,
                          fontStyle: FontStyle.italic,
                        ),
                      ),
                    ),
                  ),
                ...mailState.accounts.map((acc) {
                  final statusColor = _accountStatusColor(acc);
                  final needsReconnect =
                      acc.syncState.isError ||
                      acc.syncState == SyncConnectionState.offline ||
                      !acc.hasCredentials;
                  Future<void> openCredentials() => showDialog<void>(
                    context: context,
                    barrierColor: Colors.black.withValues(alpha: 0.65),
                    builder: (ctx) => EditAccountDialog(account: acc),
                  );
                  return Padding(
                    padding: const EdgeInsets.only(bottom: 12),
                    child: Container(
                      padding: const EdgeInsets.all(14),
                      decoration: BoxDecoration(
                        color: palette.soft,
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: palette.border),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Container(
                                width: 38,
                                height: 38,
                                decoration: BoxDecoration(
                                  color: palette.accent.withValues(alpha: 0.15),
                                  borderRadius: BorderRadius.circular(8),
                                ),
                                child: Center(
                                  child: Text(
                                    acc.initials,
                                    style: TextStyle(
                                      color: palette.accent,
                                      fontWeight: FontWeight.bold,
                                      fontSize: 13,
                                    ),
                                  ),
                                ),
                              ),
                              const SizedBox(width: 12),
                              Expanded(
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: [
                                    Text(
                                      acc.displayName,
                                      style: TextStyle(
                                        color: palette.text,
                                        fontWeight: FontWeight.w600,
                                        fontSize: 13.5,
                                      ),
                                    ),
                                    const SizedBox(height: 2),
                                    Text(
                                      acc.emailAddress,
                                      style: TextStyle(
                                        color: palette.muted,
                                        fontSize: 12,
                                      ),
                                    ),
                                    const SizedBox(height: 5),
                                    Text(
                                      '${acc.providerLabel} · ${acc.connectionMethod}',
                                      style: TextStyle(
                                        color: palette.textSecondary,
                                        fontSize: 11,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                              const SizedBox(width: 10),
                              Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 8,
                                  vertical: 4,
                                ),
                                decoration: BoxDecoration(
                                  color: statusColor.withValues(alpha: 0.12),
                                  borderRadius: BorderRadius.circular(20),
                                  border: Border.all(
                                    color: statusColor.withValues(alpha: 0.45),
                                  ),
                                ),
                                child: Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Container(
                                      width: 6,
                                      height: 6,
                                      decoration: BoxDecoration(
                                        color: statusColor,
                                        shape: BoxShape.circle,
                                      ),
                                    ),
                                    const SizedBox(width: 6),
                                    Text(
                                      !acc.autoSyncEnabled &&
                                              !acc.syncState.isError
                                          ? 'Auto sync disabled'
                                          : acc.syncState.label,
                                      style: TextStyle(
                                        color: statusColor,
                                        fontSize: 10.5,
                                        fontWeight: FontWeight.w600,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 9),
                          Text(
                            'Last successful sync: ${_formatAccountSyncTime(acc.lastSyncTime)} · Last result: ${acc.syncState.label}',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                            ),
                          ),
                          const SizedBox(height: 8),
                          Builder(
                            builder: (ctx) {
                              final rc = ref.watch(receivingConfigProvider);
                              final hasOver = rc.hasOverride(acc.id);
                              final effFreq = rc.isLoaded
                                  ? rc.effectiveFrequencyFor(acc.id)
                                  : ReceivingFrequency.fromLabel(_syncInterval);
                              return Row(
                                children: [
                                  Expanded(
                                    child: Column(
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      children: [
                                        Text(
                                          'Receiving frequency',
                                          style: TextStyle(
                                            color: palette.text,
                                            fontSize: 12,
                                            fontWeight: FontWeight.w500,
                                          ),
                                        ),
                                        Text(
                                          hasOver
                                              ? 'Custom account override (${effFreq.label})'
                                              : 'Inherited from global default (${effFreq.label})',
                                          style: TextStyle(
                                            color: hasOver
                                                ? palette.accent
                                                : palette.muted,
                                            fontSize: 10.8,
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                  if (hasOver) ...[
                                    TextButton(
                                      onPressed: () async {
                                        await ref
                                            .read(
                                              receivingConfigProvider.notifier,
                                            )
                                            .clearAccountOverride(acc.id);
                                        ref
                                            .read(mailProvider.notifier)
                                            .refreshAutoSyncSchedule();
                                      },
                                      child: const Text(
                                        'Use global',
                                        style: TextStyle(fontSize: 11),
                                      ),
                                    ),
                                    const SizedBox(width: 4),
                                  ],
                                  CelestialDropdown<int>(
                                    height: 30,
                                    minMenuWidth: 168,
                                    value: effFreq.minutes,
                                    options: [
                                      for (final f in ReceivingFrequency.values)
                                        CelestialDropdownOption(
                                          value: f.minutes,
                                          label: f.label,
                                        ),
                                    ],
                                    onChanged: (mins) async {
                                      final chosen =
                                          ReceivingFrequency.fromMinutes(mins);
                                      await ref
                                          .read(
                                            receivingConfigProvider.notifier,
                                          )
                                          .setAccountFrequencyOverride(
                                            acc.id,
                                            chosen,
                                          );
                                      ref
                                          .read(mailProvider.notifier)
                                          .refreshAutoSyncSchedule();
                                    },
                                  ),
                                ],
                              );
                            },
                          ),
                          if (acc.lastError != null &&
                              acc.lastError!.isNotEmpty)
                            Padding(
                              padding: const EdgeInsets.only(top: 6),
                              child: Text(
                                acc.lastError!,
                                style: const TextStyle(
                                  color: Colors.redAccent,
                                  fontSize: 11,
                                ),
                              ),
                            ),
                          const SizedBox(height: 10),
                          Wrap(
                            spacing: 6,
                            runSpacing: 4,
                            children: [
                              FilledButton.tonalIcon(
                                icon: const Icon(Icons.edit_outlined, size: 15),
                                label: const Text('Edit Account'),
                                onPressed: openCredentials,
                              ),
                              TextButton.icon(
                                icon: const Icon(Icons.sync_rounded, size: 15),
                                label: const Text('Sync Now'),
                                onPressed: mailState.isSyncing
                                    ? null
                                    : () => ref
                                          .read(mailProvider.notifier)
                                          .triggerSendReceive(
                                            accountId: acc.id,
                                          ),
                              ),
                              TextButton.icon(
                                icon: const Icon(Icons.info_outline, size: 15),
                                label: const Text('View Details'),
                                onPressed: () => _showAccountDiagnostics(acc),
                              ),
                              if (needsReconnect)
                                ElevatedButton.icon(
                                  icon: const Icon(
                                    Icons.refresh_rounded,
                                    size: 15,
                                  ),
                                  label: const Text('Reconnect Account'),
                                  style: ElevatedButton.styleFrom(
                                    backgroundColor: palette.accent,
                                    foregroundColor: palette.actionText,
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 12,
                                      vertical: 8,
                                    ),
                                  ),
                                  onPressed: openCredentials,
                                )
                              else
                                TextButton.icon(
                                  icon: const Icon(
                                    Icons.vpn_key_rounded,
                                    size: 15,
                                  ),
                                  label: const Text('Update Password'),
                                  onPressed: openCredentials,
                                ),
                              TextButton.icon(
                                icon: Icon(
                                  acc.autoSyncEnabled
                                      ? Icons.pause_circle_outline
                                      : Icons.play_circle_outline,
                                  size: 15,
                                ),
                                label: Text(
                                  acc.autoSyncEnabled
                                      ? 'Disable Auto Sync'
                                      : 'Enable Auto Sync',
                                ),
                                onPressed: () async {
                                  final messenger = ScaffoldMessenger.of(
                                    context,
                                  );
                                  try {
                                    await ref
                                        .read(mailProvider.notifier)
                                        .setAccountAutoSync(
                                          acc.id,
                                          !acc.autoSyncEnabled,
                                        );
                                  } catch (error) {
                                    if (mounted) {
                                      messenger.showSnackBar(
                                        SnackBar(
                                          backgroundColor: Colors.redAccent,
                                          content: Text(
                                            'Could not update automatic sync: $error',
                                          ),
                                        ),
                                      );
                                    }
                                  }
                                },
                              ),
                              TextButton.icon(
                                icon: const Icon(
                                  Icons.delete_outline_rounded,
                                  size: 15,
                                  color: Colors.redAccent,
                                ),
                                label: const Text(
                                  'Remove Account',
                                  style: TextStyle(color: Colors.redAccent),
                                ),
                                onPressed: () => _confirmRemoveAccount(acc),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  );
                }),
                const SizedBox(height: 8),
                ElevatedButton.icon(
                  onPressed: () {
                    showDialog(
                      context: context,
                      barrierColor: Colors.black.withValues(alpha: 0.65),
                      builder: (ctx) => const AccountSetupDialog(),
                    );
                  },
                  icon: const Icon(Icons.add_rounded, size: 16),
                  label: Text(
                    mailState.accounts.isEmpty
                        ? 'Connect an account'
                        : 'Add another account',
                  ),
                  style: ElevatedButton.styleFrom(
                    backgroundColor: palette.accent,
                    foregroundColor: palette.actionText,
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(8),
                    ),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 12,
                    ),
                    elevation: 0,
                  ),
                ),
              ],
            ),
          ],
        );

      case SettingsTab.backup:
      case SettingsTab.storage:
        return _buildStorageAndBackup(palette);

      case SettingsTab.general:
        return _SettingsCard(
          title: 'GENERAL',
          palette: palette,
          children: [
            _SettingsDropdownRow(
              title: 'Background sync frequency',
              subtitle:
                  'Global default for all accounts without a custom override.',
              value: ref.watch(receivingConfigProvider).isLoaded
                  ? ref
                        .watch(receivingConfigProvider)
                        .globalConfig
                        .frequency
                        .label
                  : _syncInterval,
              items: [
                for (final f in ReceivingFrequency.values) f.label,
              ],
              onChanged: (val) async {
                if (val == null) return;
                final freq = ReceivingFrequency.fromLabel(val);
                setState(() => _syncInterval = freq.label);
                try {
                  await ref
                      .read(receivingConfigProvider.notifier)
                      .setGlobalFrequency(freq);
                } catch (_) {
                  await _updateSetting('sync_interval', freq.label);
                }
                ref
                    .read(mailProvider.notifier)
                    .applyMailSetting('sync_interval', freq.label);
              },
              palette: palette,
            ),
            const Divider(height: 24),
            Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Contacts & People',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 13.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        'Excluded by architectural policy. No contact directory is stored.',
                        style: TextStyle(color: palette.muted, fontSize: 12),
                      ),
                    ],
                  ),
                ),
                Text(
                  'Excluded',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ],
            ),
          ],
        );

      case SettingsTab.notifications:
        final accounts = ref.watch(mailProvider).accounts;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _SettingsCard(
              title: 'DESKTOP NOTIFICATIONS',
              palette: palette,
              children: [
                _SettingsToggleRow(
                  title: 'Enable desktop notifications for new mail',
                  subtitle: 'Show native OS notifications with sender, subject, and optional preview.',
                  isOn: _notifyNewMail,
                  onToggle: () async {
                    final next = !_notifyNewMail;
                    setState(() => _notifyNewMail = next);
                    await _updateSetting('notify_new_mail', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Show message preview',
                  subtitle: 'Display the first lines of the message body inside the notification.',
                  isOn: _notifyShowPreview,
                  onToggle: () async {
                    final next = !_notifyShowPreview;
                    setState(() => _notifyShowPreview = next);
                    await _updateSetting(
                      'notify_show_preview',
                      next.toString(),
                    );
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Notification sound',
                  subtitle: 'Play the system notification sound when new mail arrives.',
                  isOn: _notifySound,
                  onToggle: () async {
                    final next = !_notifySound;
                    setState(() => _notifySound = next);
                    await _updateSetting('notify_sound', next.toString());
                  },
                  palette: palette,
                ),
                const Divider(height: 24),
                _SettingsToggleRow(
                  title: 'Synchronization error alerts',
                  subtitle: 'Highlight failed syncs and authentication requirements in the status bar.',
                  isOn: _notifySyncErrors,
                  onToggle: () async {
                    final next = !_notifySyncErrors;
                    setState(() => _notifySyncErrors = next);
                    await _updateSetting('notify_sync_errors', next.toString());
                  },
                  palette: palette,
                ),
                const SizedBox(height: 14),
                Align(
                  alignment: Alignment.centerLeft,
                  child: OutlinedButton.icon(
                    onPressed: () async {
                      await NotificationService.instance.showNewMailNotification(
                        EmailMessage(
                          id: 'test_notif_${DateTime.now().millisecondsSinceEpoch}',
                          accountId: accounts.isNotEmpty
                              ? accounts.first.id
                              : 'test',
                          folderId: 'inbox',
                          senderName: 'CELESTIAL Mail',
                          senderAddress: 'notifications@celestial.local',
                          toRecipients: const [],
                          subject: 'Test desktop notification',
                          snippet: 'Notifications are working. Click to focus CELESTIAL Mail.',
                          bodyText: 'Notifications are working.',
                          timestamp: DateTime.now(),
                          isRead: false,
                        ),
                        NotificationPreferences(
                          enabled: true,
                          soundEnabled: _notifySound,
                          showPreview: _notifyShowPreview,
                          dndEnabled: false,
                        ),
                      );
                    },
                    icon: Icon(
                      Icons.notifications_active_outlined,
                      size: 15,
                      color: palette.accent,
                    ),
                    label: Text(
                      'Send test notification',
                      style: TextStyle(fontSize: 12, color: palette.text),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            _SettingsCard(
              title: 'DO NOT DISTURB SCHEDULE',
              palette: palette,
              children: [
                _SettingsToggleRow(
                  title: 'Enable Do Not Disturb schedule',
                  subtitle: 'Silence desktop notifications during quiet hours (supports overnight ranges).',
                  isOn: _notifyDndEnabled,
                  onToggle: () async {
                    final next = !_notifyDndEnabled;
                    setState(() => _notifyDndEnabled = next);
                    await _updateSetting('notify_dnd_enabled', next.toString());
                  },
                  palette: palette,
                ),
                if (_notifyDndEnabled) ...[
                  const SizedBox(height: 12),
                  Row(
                    children: [
                      Expanded(
                        child: OutlinedButton(
                          onPressed: () async {
                            final parts = _notifyDndStart.split(':');
                            final picked = await showTimePicker(
                              context: context,
                              initialTime: TimeOfDay(
                                hour: int.tryParse(parts[0]) ?? 22,
                                minute: int.tryParse(parts[1]) ?? 0,
                              ),
                            );
                            if (picked != null) {
                              final formatted =
                                  '${picked.hour.toString().padLeft(2, '0')}:${picked.minute.toString().padLeft(2, '0')}';
                              setState(() => _notifyDndStart = formatted);
                              await _updateSetting(
                                'notify_dnd_start',
                                formatted,
                              );
                            }
                          },
                          child: Text(
                            'Start: $_notifyDndStart',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: OutlinedButton(
                          onPressed: () async {
                            final parts = _notifyDndEnd.split(':');
                            final picked = await showTimePicker(
                              context: context,
                              initialTime: TimeOfDay(
                                hour: int.tryParse(parts[0]) ?? 7,
                                minute: int.tryParse(parts[1]) ?? 0,
                              ),
                            );
                            if (picked != null) {
                              final formatted =
                                  '${picked.hour.toString().padLeft(2, '0')}:${picked.minute.toString().padLeft(2, '0')}';
                              setState(() => _notifyDndEnd = formatted);
                              await _updateSetting('notify_dnd_end', formatted);
                            }
                          },
                          child: Text(
                            'End: $_notifyDndEnd',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
              ],
            ),
            if (accounts.isNotEmpty) ...[
              const SizedBox(height: 16),
              _SettingsCard(
                title: 'PER-ACCOUNT & PER-FOLDER NOTIFICATIONS',
                palette: palette,
                children: [
                  for (int i = 0; i < accounts.length; i++) ...[
                    if (i > 0) const Divider(height: 20),
                    _SettingsToggleRow(
                      title: accounts[i].displayName,
                      subtitle: accounts[i].emailAddress,
                      isOn: !_notifyDisabledAccounts.contains(accounts[i].id),
                      onToggle: () async {
                        final updated = Set<String>.from(
                          _notifyDisabledAccounts,
                        );
                        if (updated.contains(accounts[i].id)) {
                          updated.remove(accounts[i].id);
                        } else {
                          updated.add(accounts[i].id);
                        }
                        setState(() => _notifyDisabledAccounts = updated);
                        await _updateSetting(
                          'notify_disabled_accounts',
                          jsonEncode(updated.toList()),
                        );
                      },
                      palette: palette,
                    ),
                    if (!_notifyDisabledAccounts.contains(accounts[i].id) &&
                        accounts[i].folders.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 8, left: 12),
                        child: Wrap(
                          spacing: 8,
                          runSpacing: 6,
                          children: accounts[i].folders.map((f) {
                            final enabled = !_notifyDisabledFolders.contains(
                              f.id,
                            );
                            return FilterChip(
                              label: Text(
                                f.name,
                                style: const TextStyle(fontSize: 11),
                              ),
                              selected: enabled,
                              onSelected: (val) async {
                                final updated = Set<String>.from(
                                  _notifyDisabledFolders,
                                );
                                if (val) {
                                  updated.remove(f.id);
                                } else {
                                  updated.add(f.id);
                                }
                                setState(
                                  () => _notifyDisabledFolders = updated,
                                );
                                await _updateSetting(
                                  'notify_disabled_folders',
                                  jsonEncode(updated.toList()),
                                );
                              },
                            );
                          }).toList(),
                        ),
                      ),
                  ],
                ],
              ),
            ],
          ],
        );

      case SettingsTab.shortcuts:
        return _KeyboardShortcutsSection(palette: palette);

      case SettingsTab.about:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            // 1. Application Identity
            _SettingsCard(
              title: 'APPLICATION IDENTITY',
              palette: palette,
              children: [
                Row(
                  crossAxisAlignment: CrossAxisAlignment.center,
                  children: [
                    Container(
                      width: 72,
                      height: 72,
                      padding: const EdgeInsets.all(6),
                      decoration: BoxDecoration(
                        color: palette.isAmoled
                            ? const Color(0xFF0E0E12)
                            : palette.soft,
                        borderRadius: BorderRadius.circular(18),
                        border: Border.all(color: palette.border),
                      ),
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(12),
                        child: Image.asset(
                          'assets/images/CelestialMail_AppIcon_Master_512.png',
                          fit: BoxFit.contain,
                          errorBuilder: (_, _, _) => Image.asset(
                            'assets/images/CelestialMail_Logo_44x44.png',
                            fit: BoxFit.contain,
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 18),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'CELESTIAL Mail',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 22,
                              fontWeight: FontWeight.w700,
                              letterSpacing: -0.4,
                            ),
                          ),
                          const SizedBox(height: 4),
                          Text(
                            'A private, local-first home for your email.',
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 13.5,
                            ),
                          ),
                          const SizedBox(height: 10),
                          Wrap(
                            spacing: 8,
                            runSpacing: 6,
                            children: [
                              Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 10,
                                  vertical: 4,
                                ),
                                decoration: BoxDecoration(
                                  color: palette.accent.withValues(alpha: 0.14),
                                  borderRadius: BorderRadius.circular(20),
                                  border: Border.all(
                                    color: palette.accent.withValues(alpha: 0.35),
                                  ),
                                ),
                                child: Text(
                                  'Version 2.0.0+1',
                                  style: TextStyle(
                                    color: palette.accent,
                                    fontSize: 11,
                                    fontWeight: FontWeight.w600,
                                    fontFeatures: const [
                                      FontFeature.tabularFigures(),
                                    ],
                                  ),
                                ),
                              ),
                              Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 10,
                                  vertical: 4,
                                ),
                                decoration: BoxDecoration(
                                  color: palette.soft,
                                  borderRadius: BorderRadius.circular(20),
                                  border: Border.all(color: palette.border),
                                ),
                                child: Text(
                                  'Windows Desktop',
                                  style: TextStyle(
                                    color: palette.textSecondary,
                                    fontSize: 11,
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ],
            ),
            const SizedBox(height: 16),

            // 2. Version & Build Information
            _SettingsCard(
              title: 'VERSION & BUILD INFORMATION',
              palette: palette,
              children: [
                _AboutInfoRow(
                  label: 'Application Version',
                  value: '2.0.0 (Build 1)',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Platform & Runtime',
                  value: 'Windows x64 · Flutter + Native Rust',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Storage Engine',
                  value: 'CelestialMail.cst v3 (ChaCha20-Poly1305 AEAD)',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Account & Mail Engine',
                  value: 'Native Rust IMAP / POP3 (PIPELINING) / SMTP',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Credential Storage',
                  value: 'Windows Credential Manager (DPAPI)',
                  palette: palette,
                ),
              ],
            ),
            const SizedBox(height: 16),

            // 2b. Serverless OTA Software Updates
            _SoftwareUpdatesCard(palette: palette),
            const SizedBox(height: 16),

            // 3. Application Description
            _SettingsCard(
              title: 'ABOUT THE APPLICATION',
              palette: palette,
              children: [
                Text(
                  'CELESTIAL Mail is a fast, local-first desktop email client built with Flutter and Rust. Your messages, attachments, metadata, and search index reside on your device in an authenticated-encrypted Celestial Storage Technology (.cst) container with incremental delta commits, while passwords and OAuth tokens stay strictly protected in Windows Credential Manager.',
                  style: TextStyle(
                    color: palette.textSecondary,
                    fontSize: 12.8,
                    height: 1.55,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),

            // 4. Publisher Information
            _SettingsCard(
              title: 'PUBLISHER',
              palette: palette,
              children: [
                _AboutInfoRow(
                  label: 'Publisher',
                  value: 'Celestial Code Co.',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Product Line',
                  value: 'CELESTIAL Mail Desktop',
                  palette: palette,
                ),
                const Divider(height: 18),
                _AboutInfoRow(
                  label: 'Copyright',
                  value: '© Celestial Code Co. All rights reserved.',
                  palette: palette,
                ),
              ],
            ),
            const SizedBox(height: 16),

            // 5, 6, 7. Legal & Open-Source Information
            _SettingsCard(
              title: 'LEGAL & LICENSES',
              palette: palette,
              children: [
                _AboutActionTile(
                  icon: Icons.menu_book_outlined,
                  title: 'Open-source licenses',
                  subtitle:
                      'View third-party notices for Flutter, Dart, and Rust dependencies.',
                  onTap: () => showLicensePage(
                    context: context,
                    applicationName: 'CELESTIAL Mail 2.0',
                    applicationVersion: '2.0.0+1',
                  ),
                  palette: palette,
                ),
                const Divider(height: 16),
                _AboutActionTile(
                  icon: Icons.policy_outlined,
                  title: 'Privacy Policy',
                  subtitle:
                      'Offline privacy notice detailing local storage and network behavior.',
                  onTap: _showPrivacyPolicyDialog,
                  palette: palette,
                ),
                const Divider(height: 16),
                _AboutActionTile(
                  icon: Icons.description_outlined,
                  title: 'Terms & Conditions',
                  subtitle:
                      'Software usage terms and conditions published by Celestial Code Co.',
                  onTap: _showTermsAndConditionsDialog,
                  palette: palette,
                ),
              ],
            ),
          ],
        );
    }
  }

  Future<void> _showEditSignatureDialog(BuildContext context) async {
    final ctrl = TextEditingController(text: _signature);
    await showDialog(
      context: context,
      builder: (ctx) {
        final palette = CelestialThemePalette.of(ctx);
        return AlertDialog(
          backgroundColor: palette.content,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: BorderSide(color: palette.border),
          ),
          title: Text(
            'Email Signature',
            style: TextStyle(
              color: palette.text,
              fontSize: 16,
              fontWeight: FontWeight.bold,
            ),
          ),
          content: SizedBox(
            width: 400,
            child: TextField(
              controller: ctrl,
              maxLines: 4,
              style: TextStyle(color: palette.text, fontSize: 13),
              decoration: InputDecoration(
                hintText: 'Enter your email signature',
                hintStyle: TextStyle(color: palette.muted),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(8),
                ),
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: Text('Cancel', style: TextStyle(color: palette.muted)),
            ),
            ElevatedButton(
              style: ElevatedButton.styleFrom(
                backgroundColor: palette.accent,
                foregroundColor: palette.actionText,
              ),
              onPressed: () {
                setState(() => _signature = ctrl.text);
                _updateSetting('signature', ctrl.text);
                Navigator.pop(ctx);
              },
              child: const Text('Save'),
            ),
          ],
        );
      },
    );
    ctrl.dispose();
  }

  Future<void> _showSendingPreferencesDialog(BuildContext context) async {
    int selectedDelay = _undoSendSeconds;
    await showDialog(
      context: context,
      builder: (ctx) {
        final palette = CelestialThemePalette.of(ctx);
        return StatefulBuilder(
          builder: (ctx, setDialogState) {
            return AlertDialog(
              backgroundColor: palette.content,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(12),
                side: BorderSide(color: palette.border),
              ),
              title: Text(
                'Sending Preferences',
                style: TextStyle(
                  color: palette.text,
                  fontSize: 16,
                  fontWeight: FontWeight.bold,
                ),
              ),
              content: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Undo send delay before SMTP submission:',
                    style: TextStyle(color: palette.muted, fontSize: 12.5),
                  ),
                  const SizedBox(height: 12),
                  CelestialDropdown<int>(
                    expanded: true,
                    value: selectedDelay,
                    options: const [
                      CelestialDropdownOption(
                        value: 0,
                        label: 'Immediate (0 seconds)',
                      ),
                      CelestialDropdownOption(value: 5, label: '5 seconds'),
                      CelestialDropdownOption(value: 10, label: '10 seconds'),
                      CelestialDropdownOption(value: 30, label: '30 seconds'),
                    ],
                    onChanged: (v) {
                      setDialogState(() => selectedDelay = v);
                    },
                  ),
                ],
              ),
              actions: [
                TextButton(
                  onPressed: () => Navigator.pop(ctx),
                  child: Text('Cancel', style: TextStyle(color: palette.muted)),
                ),
                ElevatedButton(
                  style: ElevatedButton.styleFrom(
                    backgroundColor: palette.accent,
                    foregroundColor: palette.actionText,
                  ),
                  onPressed: () {
                    setState(() => _undoSendSeconds = selectedDelay);
                    _updateSetting(
                      'undo_send_seconds',
                      selectedDelay.toString(),
                    );
                    Navigator.pop(ctx);
                  },
                  child: const Text('Save'),
                ),
              ],
            );
          },
        );
      },
    );
  }

  Future<void> _showPrivacyPolicyDialog() async {
    final storageRoot =
        NativeMailService.instance.storageRoot ??
        'the configured app data folder';
    await Navigator.of(context).push<void>(
      MaterialPageRoute<void>(
        builder: (_) => PrivacyPolicyPage(storageRoot: storageRoot),
      ),
    );
  }

  Future<void> _showTermsAndConditionsDialog() async {
    await Navigator.of(context).push<void>(
      MaterialPageRoute<void>(
        builder: (_) => const TermsAndConditionsPage(),
      ),
    );
  }

  Widget _buildStorageAndBackup(CelestialThemePalette palette) {
    final repo = ref.read(mailRepositoryProvider);
    final storageService = NativeMailService.instance;
    final storageRoot = storageService.storageRoot;
    final infoFuture = _storageInfoFuture ??= repo.getStorageInfo();
    final usageFuture = _storageUsageFuture ??= storageRoot == null
        ? Future<StorageUsage>.error(
            StateError('Storage location is not initialized.'),
          )
        : storageService.getStorageUsage();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        // Section A — STORAGE & BACKUP (strictly 4 clean actions)
        _SettingsCard(
          title: 'STORAGE & BACKUP',
          palette: palette,
          children: [
            FutureBuilder<Map<String, dynamic>>(
              future: infoFuture,
              builder: (context, snapshot) {
                final info = snapshot.data ?? const <String, dynamic>{};
                final activePath =
                    info['active_cst_path']?.toString() ??
                    (storageRoot != null
                        ? '$storageRoot${Platform.pathSeparator}CelestialMail.cst'
                        : 'Not initialized');
                final verified =
                    info['verified'] == true &&
                    (info['index_in_sync'] ?? true) == true;
                final fileBytes =
                    (info['file_size_bytes'] as num?)?.toInt() ?? 0;
                final storedMsgs =
                    (info['stored_messages'] as num?)?.toInt() ??
                    (info['message_count'] as num?)?.toInt() ??
                    0;
                final attBytes =
                    (info['attachment_storage_bytes'] as num?)?.toInt() ?? 0;
                final lastCommit = info['last_commit_utc']?.toString() ?? 'N/A';

                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Icon(
                          verified
                              ? Icons.verified_user_outlined
                              : Icons.storage_outlined,
                          size: 16,
                          color: verified ? palette.statusOnline : palette.accent,
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            verified
                                ? 'CelestialMail.cst · Verified'
                                : 'CelestialMail.cst · Encrypted Single-File Store',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 13,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: 6),
                    SelectableText(
                      activePath,
                      style: TextStyle(color: palette.accent, fontSize: 12),
                    ),
                    const SizedBox(height: 10),
                    FutureBuilder<StorageUsage>(
                      future: usageFuture,
                      builder: (context, usageSnap) {
                        final available = usageSnap.hasData
                            ? _formatStorageSize(usageSnap.data!.availableBytes)
                            : '—';
                        return Wrap(
                          spacing: 22,
                          runSpacing: 10,
                          children: [
                            _StorageMetric(
                              label: 'Container size',
                              value: _formatStorageSize(fileBytes),
                              palette: palette,
                            ),
                            _StorageMetric(
                              label: 'Stored emails',
                              value: '$storedMsgs',
                              palette: palette,
                            ),
                            _StorageMetric(
                              label: 'Attachments',
                              value: _formatStorageSize(attBytes),
                              palette: palette,
                            ),
                            _StorageMetric(
                              label: 'Available disk space',
                              value: available,
                              palette: palette,
                            ),
                          ],
                        );
                      },
                    ),
                    const SizedBox(height: 8),
                    Text(
                      'Last commit: $lastCommit · Credentials stay protected in Windows Credential Manager.',
                      style: TextStyle(color: palette.muted, fontSize: 11.5),
                    ),
                  ],
                );
              },
            ),
            const SizedBox(height: 14),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                FilledButton.icon(
                  onPressed: _storageBusy ? null : _createDatabaseBackup,
                  icon: const Icon(Icons.backup_outlined, size: 16),
                  label: const Text('Create Backup'),
                ),
                OutlinedButton.icon(
                  onPressed: _storageBusy ? null : _openCstStorage,
                  icon: const Icon(Icons.file_open_outlined, size: 16),
                  label: const Text('Open .cst File'),
                ),
                OutlinedButton.icon(
                  onPressed: _storageBusy ? null : _changeStorageLocation,
                  icon: const Icon(Icons.drive_file_move_outline, size: 16),
                  label: const Text('Change Storage Location'),
                ),
                OutlinedButton.icon(
                  onPressed: _storageBusy ? null : _openStorageFolder,
                  icon: const Icon(Icons.folder_open_outlined, size: 16),
                  label: const Text('Open Storage Folder'),
                ),
              ],
            ),
            if (_storageBusy) ...[
              const SizedBox(height: 10),
              const LinearProgressIndicator(minHeight: 2),
            ],
            if (_storageError != null) ...[
              const SizedBox(height: 10),
              Text(
                _storageError!,
                style: const TextStyle(color: Colors.redAccent, fontSize: 12),
              ),
            ] else if (_backupStatusMessage != null) ...[
              const SizedBox(height: 10),
              SelectableText(
                _backupStatusMessage!,
                style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
              ),
            ],
          ],
        ),
        const SizedBox(height: 18),
        // Section B — MAIL RETENTION & CLEANUP (unified single feature)
        const AutomaticEmailCleanupCard(),
      ],
    );
  }

  String _getTabTitle(SettingsTab tab) {
    switch (tab) {
      case SettingsTab.general:
        return 'General';
      case SettingsTab.appearance:
        return 'Appearance';
      case SettingsTab.mail:
        return 'Mail';
      case SettingsTab.rules:
        return 'Filters & Rules';
      case SettingsTab.network:
        return 'Network';
      case SettingsTab.accounts:
        return 'Accounts';
      case SettingsTab.privacy:
        return 'Privacy & security';
      case SettingsTab.notifications:
        return 'Notifications';
      case SettingsTab.shortcuts:
        return 'Keyboard shortcuts';
      case SettingsTab.storage:
        return 'Storage & backup';
      case SettingsTab.backup:
        return 'Storage & backup';
      case SettingsTab.about:
        return 'About';
    }
  }

  String _getTabSubtitle(SettingsTab tab) {
    switch (tab) {
      case SettingsTab.mail:
        return 'Make your mail work the way you do.';
      case SettingsTab.rules:
        return 'Automatically organize, label, categorize, and route mail like Gmail filters.';
      case SettingsTab.network:
        return 'Control synchronization, downloads, and connection checks.';
      case SettingsTab.appearance:
        return 'Customize colors, glass panels, and ambient vignettes.';
      case SettingsTab.privacy:
        return 'Review local data storage, provider communication, and privacy controls.';
      default:
        return 'Manage your preferences for CELESTIAL Mail.';
    }
  }
}

class _SettingsCategoryLabel extends StatelessWidget {
  final String label;
  final CelestialThemePalette palette;

  const _SettingsCategoryLabel(this.label, {required this.palette});

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(10, 18, 8, 6),
    child: Text(
      label,
      style: TextStyle(
        color: palette.muted,
        fontSize: 9.5,
        fontWeight: FontWeight.w700,
        letterSpacing: 1.0,
      ),
    ),
  );
}

class _CategoryItem extends StatelessWidget {
  final String label;
  final bool isSelected;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _CategoryItem({
    required this.label,
    required this.isSelected,
    required this.onTap,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          width: double.infinity,
          margin: const EdgeInsets.only(bottom: 2),
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
          decoration: BoxDecoration(
            color: isSelected ? palette.selectedNav : Colors.transparent,
            borderRadius: BorderRadius.circular(8),
          ),
          child: Text(
            label,
            style: TextStyle(
              color: isSelected
                  ? (palette.isDark ? Colors.white : palette.accent)
                  : palette.textSecondary,
              fontSize: 13,
              fontWeight: isSelected ? FontWeight.w600 : FontWeight.w400,
              letterSpacing: -0.1,
            ),
          ),
        ),
      ),
    );
  }
}

class _SettingsCard extends StatelessWidget {
  final String title;
  final List<Widget> children;
  final CelestialThemePalette palette;

  const _SettingsCard({
    required this.title,
    required this.children,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(22),
      decoration: BoxDecoration(
        color: palette.isDark
            ? palette.soft.withValues(alpha: 0.72)
            : palette.content,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: palette.border, width: 0.9),
        boxShadow: [
          BoxShadow(
            color: Colors.black.withValues(alpha: palette.isDark ? 0.18 : 0.04),
            blurRadius: 12,
            offset: const Offset(0, 3),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title,
            style: TextStyle(
              color: palette.muted,
              fontSize: 11,
              fontWeight: FontWeight.w700,
              letterSpacing: 1.1,
            ),
          ),
          const SizedBox(height: 16),
          ...children,
        ],
      ),
    );
  }
}

class _StorageMetric extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;

  const _StorageMetric({
    required this.label,
    required this.value,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: TextStyle(color: palette.muted, fontSize: 11.5)),
        const SizedBox(height: 3),
        Text(
          value,
          style: TextStyle(
            color: palette.text,
            fontSize: 13,
            fontWeight: FontWeight.w600,
          ),
        ),
      ],
    );
  }
}

class _SettingsDropdownRow extends StatelessWidget {
  final String title;
  final String subtitle;
  final String value;
  final List<String> items;
  final ValueChanged<String?> onChanged;
  final CelestialThemePalette palette;

  const _SettingsDropdownRow({
    required this.title,
    required this.subtitle,
    required this.value,
    required this.items,
    required this.onChanged,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                subtitle,
                style: TextStyle(color: palette.muted, fontSize: 11.5),
              ),
            ],
          ),
        ),
        CelestialDropdown<String>(
          value: items.contains(value) ? value : items.first,
          options: [
            for (final item in items)
              CelestialDropdownOption(value: item, label: item),
          ],
          onChanged: (val) => onChanged(val),
        ),
      ],
    );
  }
}

class _SoftwareUpdatesCard extends ConsumerWidget {
  final CelestialThemePalette palette;
  const _SoftwareUpdatesCard({required this.palette});

  static String _formatBytes(int bytes) {
    if (bytes <= 0) return '0 B';
    if (bytes < 1024) return '$bytes B';
    const units = ['KB', 'MB', 'GB'];
    var v = bytes / 1024.0;
    var u = 0;
    while (v >= 1024 && u < units.length - 1) {
      v /= 1024.0;
      u++;
    }
    return '${v.toStringAsFixed(1)} ${units[u]}';
  }

  static String _phaseLabel(String phase) {
    switch (phase) {
      case 'checking':
        return 'Checking';
      case 'up_to_date':
        return 'Up to date';
      case 'available':
        return 'Update available';
      case 'downloading':
        return 'Downloading';
      case 'verifying':
        return 'Verifying';
      case 'ready_to_install':
        return 'Ready to install';
      case 'deferred':
        return 'Deferred';
      case 'scheduled':
        return 'Awaiting restart';
      case 'installed':
        return 'Installed';
      case 'install_failed':
        return 'Install failed';
      case 'installing':
        return 'Scheduling';
      case 'error':
        return 'Error';
      default:
        return 'Idle';
    }
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final updateState = ref.watch(updateServiceProvider);
    final notifier = ref.read(updateServiceProvider.notifier);
    final st = updateState.status;
    final bool isTrustLocked = st.stateCorrupted ||
        st.recoveryRequired ||
        st.pendingRecoveryState != null ||
        st.anchorProtectionMode == 'vault_corrupted' ||
        (st.requireAuthenticatedTrustStore &&
            st.anchorProtectionMode != 'os_vault_hmac');

    final Color badgeColor = switch (st.phase) {
      'ready_to_install' || 'up_to_date' || 'installed' => const Color(0xFF10B981),
      'available' || 'downloading' || 'verifying' || 'checking' || 'scheduled' => palette.accent,
      'error' || 'install_failed' => const Color(0xFFEF4444),
      _ => palette.muted,
    };

    return _SettingsCard(
      title: 'SOFTWARE UPDATES',
      palette: palette,
      children: [
        Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Text(
                        'Signed Serverless OTA Updates',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 13.2,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 8,
                          vertical: 2,
                        ),
                        decoration: BoxDecoration(
                          color: badgeColor.withValues(alpha: 0.14),
                          borderRadius: BorderRadius.circular(12),
                          border: Border.all(
                            color: badgeColor.withValues(alpha: 0.35),
                          ),
                        ),
                        child: Text(
                          _phaseLabel(st.phase),
                          style: TextStyle(
                            color: badgeColor,
                            fontSize: 10.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 4),
                  Text(
                    st.message.isNotEmpty
                        ? st.message
                        : 'Verified via Ed25519 manifest signatures and SHA-256 package checksums.',
                    style: TextStyle(
                      color: (st.phase == 'error' || st.phase == 'install_failed')
                          ? const Color(0xFFEF4444)
                          : palette.textSecondary,
                      fontSize: 11.8,
                      height: 1.4,
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(width: 12),
            if (st.isBusy && st.phase == 'downloading')
              OutlinedButton.icon(
                onPressed: notifier.cancelDownload,
                icon: const Icon(Icons.pause_rounded, size: 15),
                label: const Text('Pause'),
              )
            else if (st.isReadyToInstall)
              FilledButton.icon(
                onPressed: (!updateState.supported || isTrustLocked)
                    ? null
                    : () => notifier.installUpdate(restartAfter: true),
                style: FilledButton.styleFrom(backgroundColor: palette.accent),
                icon: const Icon(Icons.restart_alt_rounded, size: 15),
                label: const Text('Install & Restart'),
              )
            else if (st.phase == 'available' ||
                st.phase == 'deferred' ||
                (st.phase == 'error' &&
                    st.availableVersion != null &&
                    !isTrustLocked))
              FilledButton.icon(
                onPressed: (!updateState.supported || isTrustLocked)
                    ? null
                    : notifier.downloadUpdate,
                style: FilledButton.styleFrom(backgroundColor: palette.accent),
                icon: const Icon(Icons.download_rounded, size: 15),
                label: Text(
                  st.downloadedBytes > 0
                      ? 'Resume Download'
                      : (st.phase == 'error'
                          ? 'Retry Download'
                          : 'Download Update'),
                ),
              )
            else
              OutlinedButton.icon(
                onPressed: (!updateState.supported || st.isBusy || isTrustLocked)
                    ? null
                    : notifier.checkForUpdates,
                icon: st.phase == 'checking'
                    ? const SizedBox(
                        width: 13,
                        height: 13,
                        child: CircularProgressIndicator(strokeWidth: 1.8),
                      )
                    : const Icon(Icons.system_update_alt_rounded, size: 15),
                label: const Text('Check for Updates'),
              ),
          ],
        ),
        if (st.phase == 'downloading' || st.phase == 'verifying') ...[
          const SizedBox(height: 12),
          ClipRRect(
            borderRadius: BorderRadius.circular(6),
            child: TweenAnimationBuilder<double>(
              duration: CelestialMotion.resolve(context, CelestialMotion.normal),
              curve: CelestialMotion.enter,
              tween: Tween<double>(end: st.progressFraction.clamp(0.0, 1.0)),
              builder: (_, val, _) => LinearProgressIndicator(
                value: st.phase == 'verifying' ? null : (val > 0 ? val : null),
                minHeight: 6,
                backgroundColor: palette.soft,
                valueColor: AlwaysStoppedAnimation<Color>(palette.accent),
              ),
            ),
          ),
          const SizedBox(height: 6),
          Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Text(
                st.assetFileName ?? 'Update package',
                style: TextStyle(color: palette.muted, fontSize: 11),
              ),
              Text(
                st.phase == 'verifying'
                    ? 'Verifying Ed25519 + SHA-256...'
                    : '${_formatBytes(st.downloadedBytes)} / ${_formatBytes(st.assetSizeBytes)} (${(st.progressFraction * 100).toStringAsFixed(0)}%)',
                style: TextStyle(
                  color: palette.textSecondary,
                  fontSize: 11,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ],
          ),
        ],
        if (st.phase == 'available' || st.isReadyToInstall) ...[
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: TextButton(
              onPressed: (!updateState.supported || isTrustLocked)
                  ? null
                  : notifier.deferUpdate,
              child: Text(
                'Defer until later',
                style: TextStyle(color: palette.textSecondary, fontSize: 12),
              ),
            ),
          ),
        ],
        if (!st.hasTrustedKey && updateState.supported) ...[
          const SizedBox(height: 10),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            decoration: BoxDecoration(
              color: palette.soft,
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: palette.border),
            ),
            child: Text(
              'Security notice: No Ed25519 release public key is embedded in this development build. Unsigned manifests are strictly rejected.',
              style: TextStyle(color: palette.muted, fontSize: 11.2, height: 1.35),
            ),
          ),
        ],
        if (updateState.actionNotice != null) ...[
          const SizedBox(height: 8),
          Text(
            updateState.actionNotice!,
            style: TextStyle(color: palette.accent, fontSize: 11.5),
          ),
        ],
        const Divider(height: 22),
        Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Release channel',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 12.8,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  Text(
                    'GitHub Releases + signed GitHub Pages manifests',
                    style: TextStyle(color: palette.muted, fontSize: 11.2),
                  ),
                ],
              ),
            ),
            SizedBox(
              width: 170,
              child: CelestialDropdown<String>(
                value: st.channel,
                enabled: updateState.supported && !st.isBusy && !isTrustLocked,
                options: const [
                  CelestialDropdownOption(
                    value: 'stable',
                    label: 'Stable',
                    subtitle: 'Recommended releases',
                    icon: Icons.verified_outlined,
                  ),
                  CelestialDropdownOption(
                    value: 'beta',
                    label: 'Beta',
                    subtitle: 'Early preview builds',
                    icon: Icons.science_outlined,
                  ),
                  CelestialDropdownOption(
                    value: 'dev',
                    label: 'Developer',
                    subtitle: 'Frequent dev snapshots',
                    icon: Icons.developer_mode_outlined,
                  ),
                ],
                onChanged: notifier.setChannel,
              ),
            ),
          ],
        ),
        const Divider(height: 18),
        _SettingsToggleRow(
          title: 'Check for updates automatically',
          subtitle:
              'Checks the selected channel quietly on launch. User mail data, keys, and .cst storage are preserved across updates.',
          isOn: st.autoCheck,
          palette: palette,
          onToggle: () {
            if (!st.autoCheck && isTrustLocked) return;
            notifier.setAutoCheck(!st.autoCheck);
          },
        ),
        const Divider(height: 18),
        _AboutInfoRow(
          label: 'Installed App / Rust Engine',
          value:
              'v${st.installedVersion} (Build ${st.installedBuild}) · engine v${st.rustEngineVersion}',
          palette: palette,
        ),
        const Divider(height: 14),
        _AboutInfoRow(
          label: 'Detected Target',
          value: '${st.os} / ${st.arch}',
          palette: palette,
        ),
        const Divider(height: 14),
        _AboutInfoRow(
          label: 'Replay-Anchor Protection',
          value: switch (st.anchorProtectionMode) {
            'os_vault_hmac' => 'OS Vault HMAC (${st.trustStoreBackend})',
            'vault_corrupted' => 'Vault Corrupted — Locked (${st.trustStoreBackend})',
            _ => st.requireAuthenticatedTrustStore
                ? 'Unavailable — Fail-Closed (${st.trustStoreBackend})'
                : 'Unauthenticated Local (${st.trustStoreBackend})',
          },
          palette: palette,
        ),
        if (st.trustStoreError != null) ...[
          const SizedBox(height: 8),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            decoration: BoxDecoration(
              color: (st.anchorProtectionMode == 'vault_corrupted' ||
                      st.requireAuthenticatedTrustStore
                  ? const Color(0xFFEF4444)
                  : const Color(0xFFF59E0B))
                  .withValues(alpha: 0.12),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(
                color: (st.anchorProtectionMode == 'vault_corrupted' ||
                        st.requireAuthenticatedTrustStore
                    ? const Color(0xFFEF4444)
                    : const Color(0xFFF59E0B))
                    .withValues(alpha: 0.35),
              ),
            ),
            child: Text(
              'Trust store: ${st.trustStoreError}',
              style: TextStyle(
                color: st.anchorProtectionMode == 'vault_corrupted' ||
                        st.requireAuthenticatedTrustStore
                    ? const Color(0xFFEF4444)
                    : const Color(0xFFF59E0B),
                fontSize: 11.2,
                height: 1.35,
              ),
            ),
          ),
        ],
        if (st.recoveryGeneration > 0) ...[
          const Divider(height: 14),
          _AboutInfoRow(
            label: 'Recovery Generation',
            value:
                '${st.recoveryGeneration}${st.lastRecoveryMode != null ? ' (${st.lastRecoveryMode})' : ''}',
            palette: palette,
          ),
        ],
        if (st.rollbackAvailableVersion != null) ...[
          const Divider(height: 14),
          _AboutInfoRow(
            label: 'Rollback Baseline',
            value: 'v${st.rollbackAvailableVersion} preserved',
            palette: palette,
          ),
        ],
        if (st.pendingInstallVersion != null) ...[
          const Divider(height: 14),
          _AboutInfoRow(
            label: 'Pending Post-Restart Verification',
            value: 'v${st.pendingInstallVersion} (awaiting restart)',
            palette: palette,
          ),
        ],
        if (st.pendingRecoveryState != null) ...[
          const Divider(height: 14),
          _AboutInfoRow(
            label: 'Pending Recovery Transaction',
            value:
                '${st.pendingRecoveryState}${st.pendingRecoveryTargetGeneration != null ? ' (target gen ${st.pendingRecoveryTargetGeneration})' : ''}',
            palette: palette,
          ),
        ],
        if (st.stateCorrupted ||
            st.recoveryRequired ||
            st.pendingRecoveryState != null) ...[
          const SizedBox(height: 10),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            decoration: BoxDecoration(
              color: const Color(0xFFEF4444).withValues(alpha: 0.12),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(
                color: const Color(0xFFEF4444).withValues(alpha: 0.35),
              ),
            ),
            child: Text(
              st.pendingRecoveryState != null
                  ? 'An OTA recovery transaction (${st.pendingRecoveryState}) is pending and locked fail-closed. Explicit fresh recovery authorization is required before updates can resume.'
                  : 'Update state is untrusted (corrupted, tampered, or missing) and locked fail-closed. Explicit authorized recovery is required before updates can resume.',
              style: const TextStyle(color: Color(0xFFEF4444), fontSize: 11.2, height: 1.35),
            ),
          ),
        ],
      ],
    );
  }
}

class _AboutInfoRow extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;

  const _AboutInfoRow({
    required this.label,
    required this.value,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Expanded(
          child: Text(
            label,
            style: TextStyle(color: palette.muted, fontSize: 12.5),
          ),
        ),
        const SizedBox(width: 12),
        Flexible(
          flex: 2,
          child: Text(
            value,
            textAlign: TextAlign.right,
            style: TextStyle(
              color: palette.text,
              fontSize: 12.5,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
      ],
    );
  }
}

class _AboutActionTile extends StatefulWidget {
  final IconData icon;
  final String title;
  final String subtitle;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _AboutActionTile({
    required this.icon,
    required this.title,
    required this.subtitle,
    required this.onTap,
    required this.palette,
  });

  @override
  State<_AboutActionTile> createState() => _AboutActionTileState();
}

class _AboutActionTileState extends State<_AboutActionTile> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onTap,
        child: AnimatedContainer(
          duration: CelestialMotion.resolve(context, CelestialMotion.fast),
          curve: CelestialMotion.enter,
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          decoration: BoxDecoration(
            color: _hovered ? p.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(10),
          ),
          child: Row(
            children: [
              Container(
                width: 34,
                height: 34,
                decoration: BoxDecoration(
                  color: p.soft,
                  borderRadius: BorderRadius.circular(9),
                  border: Border.all(color: p.border),
                ),
                child: Icon(widget.icon, size: 17, color: p.accent),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      widget.title,
                      style: TextStyle(
                        color: p.text,
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      widget.subtitle,
                      style: TextStyle(color: p.muted, fontSize: 11.5),
                    ),
                  ],
                ),
              ),
              Icon(Icons.chevron_right_rounded, size: 18, color: p.muted),
            ],
          ),
        ),
      ),
    );
  }
}

class _SettingsToggleRow extends StatelessWidget {
  final String title;
  final String subtitle;
  final bool isOn;
  final VoidCallback onToggle;
  final CelestialThemePalette palette;

  const _SettingsToggleRow({
    required this.title,
    required this.subtitle,
    required this.isOn,
    required this.onToggle,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                subtitle,
                style: TextStyle(color: palette.muted, fontSize: 11.5),
              ),
            ],
          ),
        ),
        MouseRegion(
          cursor: SystemMouseCursors.click,
          child: GestureDetector(
            onTap: onToggle,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
              decoration: BoxDecoration(
                color: isOn ? palette.accent : (palette.hover),
                borderRadius: BorderRadius.circular(16),
              ),
              child: Text(
                isOn ? 'On' : 'Off',
                style: TextStyle(
                  color: isOn ? palette.actionText : palette.muted,
                  fontSize: 12,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _SettingsActionRow extends StatelessWidget {
  final String title;
  final String subtitle;
  final String btnLabel;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _SettingsActionRow({
    required this.title,
    required this.subtitle,
    required this.btnLabel,
    required this.onTap,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                subtitle,
                style: TextStyle(color: palette.muted, fontSize: 11.5),
              ),
            ],
          ),
        ),
        MouseRegion(
          cursor: SystemMouseCursors.click,
          child: GestureDetector(
            onTap: onTap,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 7),
              decoration: BoxDecoration(
                color: palette.hover,
                borderRadius: BorderRadius.circular(8),
              ),
              child: Text(
                btnLabel,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 12,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

class _SettingsTextInputRow extends StatelessWidget {
  final String label;
  final String hintText;
  final TextEditingController controller;
  final VoidCallback onSave;
  final CelestialThemePalette palette;

  const _SettingsTextInputRow({
    required this.label,
    required this.hintText,
    required this.controller,
    required this.onSave,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(
              child: TextField(
                controller: controller,
                style: TextStyle(color: palette.text, fontSize: 12.5),
                decoration: InputDecoration(
                  labelText: label,
                  hintText: hintText,
                  labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                  filled: true,
                  fillColor: palette.soft,
                  contentPadding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 10,
                  ),
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                  enabledBorder: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(8),
                    borderSide: BorderSide(color: palette.border),
                  ),
                ),
              ),
            ),
            const SizedBox(width: 8),
            ElevatedButton(
              onPressed: onSave,
              style: ElevatedButton.styleFrom(
                backgroundColor: palette.accent,
                foregroundColor: palette.actionText,
                padding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 12,
                ),
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(8),
                ),
              ),
              child: const Text(
                'Save',
                style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600),
              ),
            ),
          ],
        ),
      ],
    );
  }
}

class _LiveStatBadge extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;

  const _LiveStatBadge({
    required this.label,
    required this.value,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(label, style: TextStyle(color: palette.muted, fontSize: 10)),
        const SizedBox(height: 2),
        Text(
          value,
          style: TextStyle(
            color: palette.text,
            fontSize: 12.5,
            fontWeight: FontWeight.w600,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        ),
      ],
    );
  }
}

class _ShortcutRow extends StatelessWidget {
  final String keys;
  final String description;
  final CelestialThemePalette palette;

  const _ShortcutRow({
    required this.keys,
    required this.description,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Expanded(
          child: Text(
            description,
            style: TextStyle(color: palette.text, fontSize: 13),
          ),
        ),
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(6),
            border: Border.all(color: palette.border),
          ),
          child: Text(
            keys,
            style: TextStyle(
              color: palette.accent,
              fontSize: 12,
              fontWeight: FontWeight.w600,
            ),
          ),
        ),
      ],
    );
  }
}

class _KeyboardShortcutsSection extends ConsumerStatefulWidget {
  final CelestialThemePalette palette;
  const _KeyboardShortcutsSection({required this.palette});

  @override
  ConsumerState<_KeyboardShortcutsSection> createState() =>
      _KeyboardShortcutsSectionState();
}

class _KeyboardShortcutsSectionState
    extends ConsumerState<_KeyboardShortcutsSection> {
  ShortcutActionId? _capturingAction;
  final FocusNode _captureFocus = FocusNode();

  @override
  void dispose() {
    _captureFocus.dispose();
    super.dispose();
  }

  static bool _isModifierKey(LogicalKeyboardKey key) {
    return key == LogicalKeyboardKey.controlLeft ||
        key == LogicalKeyboardKey.controlRight ||
        key == LogicalKeyboardKey.shiftLeft ||
        key == LogicalKeyboardKey.shiftRight ||
        key == LogicalKeyboardKey.altLeft ||
        key == LogicalKeyboardKey.altRight ||
        key == LogicalKeyboardKey.metaLeft ||
        key == LogicalKeyboardKey.metaRight;
  }

  @override
  Widget build(BuildContext context) {
    final palette = widget.palette;
    final shortcutState = ref.watch(shortcutProvider);
    final conflicts = shortcutState.findConflicts();

    return KeyboardListener(
      focusNode: _captureFocus,
      onKeyEvent: (event) async {
        if (_capturingAction == null || event is! KeyDownEvent) return;
        if (_isModifierKey(event.logicalKey)) return;
        if (event.logicalKey == LogicalKeyboardKey.escape) {
          setState(() => _capturingAction = null);
          return;
        }
        final kb = HardwareKeyboard.instance;
        final activator = SingleActivator(
          event.logicalKey,
          control: kb.isControlPressed,
          shift: kb.isShiftPressed,
          alt: kb.isAltPressed,
          meta: kb.isMetaPressed,
        );
        final target = _capturingAction!;
        setState(() => _capturingAction = null);
        await ref.read(shortcutProvider.notifier).rebind(target, activator);
      },
      child: _SettingsCard(
        title: 'KEYBOARD SHORTCUTS',
        palette: palette,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  'Click any shortcut badge and press a key combination to rebind (Esc to cancel).',
                  style: TextStyle(color: palette.muted, fontSize: 12),
                ),
              ),
              TextButton.icon(
                onPressed: () => ref.read(shortcutProvider.notifier).resetAll(),
                icon: const Icon(Icons.restore_rounded, size: 15),
                label: const Text('Reset all', style: TextStyle(fontSize: 12)),
              ),
            ],
          ),
          if (conflicts.isNotEmpty) ...[
            const SizedBox(height: 8),
            Container(
              padding: const EdgeInsets.all(10),
              decoration: BoxDecoration(
                color: Colors.amber.withValues(alpha: 0.14),
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: Colors.amber.withValues(alpha: 0.5)),
              ),
              child: Row(
                children: [
                  const Icon(
                    Icons.warning_amber_rounded,
                    size: 16,
                    color: Colors.amber,
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      'Duplicate key bindings detected (${conflicts.length} actions). Rebind conflicting shortcuts below.',
                      style: TextStyle(color: palette.text, fontSize: 12),
                    ),
                  ),
                ],
              ),
            ),
          ],
          const SizedBox(height: 12),
          for (int i = 0; i < kDefaultShortcuts.length; i++) ...[
            if (i > 0) const Divider(height: 16),
            Builder(
              builder: (context) {
                final def = kDefaultShortcuts[i];
                final current =
                    shortcutState.bindings[def.id] ?? def.defaultActivator;
                final isCapturing = _capturingAction == def.id;
                final hasConflict = conflicts.containsKey(def.id);
                final isCustom =
                    ShortcutCodec.signature(current) !=
                    ShortcutCodec.signature(def.defaultActivator);
                return Row(
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            def.label,
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 13,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                          Text(
                            def.description,
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                        ],
                      ),
                    ),
                    if (isCustom)
                      IconButton(
                        tooltip:
                            'Reset to default (${ShortcutCodec.format(def.defaultActivator)})',
                        icon: Icon(
                          Icons.undo_rounded,
                          size: 15,
                          color: palette.muted,
                        ),
                        onPressed: () => ref
                            .read(shortcutProvider.notifier)
                            .resetOne(def.id),
                      ),
                    InkWell(
                      borderRadius: BorderRadius.circular(6),
                      onTap: () {
                        setState(() => _capturingAction = def.id);
                        _captureFocus.requestFocus();
                      },
                      child: Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 10,
                          vertical: 5,
                        ),
                        decoration: BoxDecoration(
                          color: isCapturing
                              ? palette.accent.withValues(alpha: 0.2)
                              : hasConflict
                              ? Colors.amber.withValues(alpha: 0.18)
                              : (palette.soft),
                          borderRadius: BorderRadius.circular(6),
                          border: Border.all(
                            color: isCapturing
                                ? palette.accent
                                : hasConflict
                                ? Colors.amber
                                : palette.border,
                          ),
                        ),
                        child: Text(
                          isCapturing
                              ? 'Press keys…'
                              : ShortcutCodec.format(current),
                          style: TextStyle(
                            color: hasConflict ? Colors.amber : palette.accent,
                            fontSize: 12,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ),
                  ],
                );
              },
            ),
          ],
          const Divider(height: 20),
          _ShortcutRow(
            keys: 'Ctrl + Enter',
            description: 'Send email from Compose view',
            palette: palette,
          ),
        ],
      ),
    );
  }
}
