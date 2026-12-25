import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_account.dart';
import '../../core/models/email_message.dart';
import '../../core/models/sync_status.dart';
import '../../core/notifications/notification_service.dart';
import '../../core/shortcuts/shortcut_registry.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../navigation/navigation_provider.dart';
import '../calendar/calendar_provider.dart';
import '../mail/mail_provider.dart';
import '../accounts/account_setup_dialog.dart';
import '../accounts/sync_diagnostics_dialog.dart';
import '../import/import_wizard_dialog.dart';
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
  Future<Map<String, dynamic>>? _layoutInspectionFuture;
  Map<String, dynamic>? _layoutMigrationResult;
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
  Map<String, dynamic>? _storageDiagnostics;

  @override
  void initState() {
    super.initState();
    _applyRequestedTab(ref.read(navigationProvider).requestedSettingsTab);
    _loadSettings();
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
      if (mounted)
        setState(
          () => _backupStatusMessage = 'Could not open storage folder: $e',
        );
    }
  }

  Future<void> _resetStorageData() async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Reset all local data?'),
        content: const SizedBox(
          width: 440,
          child: Text(
            'This will permanently remove all connected accounts and their saved credentials, '
            'delete local emails, attachments, downloads, imports, exports, and backups, '
            'and reset all settings to their defaults.\n\n'
            'CELESTIAL Mail will restart automatically after resetting.',
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialogContext, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: const Color(0xFFEF4444),
              foregroundColor: Colors.white,
            ),
            onPressed: () => Navigator.pop(dialogContext, true),
            child: const Text('Reset & Restart'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    setState(() {
      _storageBusy = true;
      _backupStatusMessage = null;
    });
    try {
      await NativeMailService.instance.resetAllData();
      await Process.start(
        Platform.resolvedExecutable,
        Platform.executableArguments,
        mode: ProcessStartMode.detached,
      );
      exit(0);
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageBusy = false;
          _backupStatusMessage = 'Reset failed: $e';
        });
      }
    }
  }

  Future<void> _switchLocalProfile() async {
    try {
      final service = NativeMailService.instance;
      final profiles = await service.knownProfilePaths();
      if (!mounted) return;
      if (profiles.isEmpty) {
        setState(
          () => _backupStatusMessage = 'No saved local profiles were found. Existing storage remains unchanged.',
        );
        return;
      }
      final selected = await showDialog<String>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Switch local profile'),
          content: SizedBox(
            width: 420,
            child: ListView(
              shrinkWrap: true,
              children: [
                for (final path in profiles)
                  ListTile(
                    leading: Icon(
                      path.toLowerCase() == service.storageRoot?.toLowerCase()
                          ? Icons.check_circle_outline
                          : Icons.folder_outlined,
                    ),
                    title: Text(
                      path,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    ),
                    onTap: () => Navigator.pop(context, path),
                  ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
          ],
        ),
      );
      if (selected == null || !mounted) return;
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Restart with this profile?'),
          content: Text(
            'CELESTIAL Mail will restart using:\n\n$selected\n\nYour other profiles will remain unchanged.',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Restart'),
            ),
          ],
        ),
      );
      if (confirmed != true) return;
      await service.restartWithStoragePath(selected);
    } catch (error) {
      if (mounted) {
        setState(
          () => _backupStatusMessage = 'Could not switch profile: $error',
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
      _layoutInspectionFuture = null;
    });
  }

  Future<void> _runLayoutMigration({required bool dryRun}) async {
    if (!dryRun) {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (dialogContext) => AlertDialog(
          title: const Text('Organize filesystem layout?'),
          content: const SizedBox(
            width: 460,
            child: Text(
              'CELESTIAL Mail will:\n'
              '1. Create a verified .cst backup inside Backups/Automatic/.\n'
              '2. Ensure all 30 structured folders exist.\n'
              '3. Copy legacy attachment files into Attachments/<Account_ID>/Incoming/.\n'
              '4. Verify SHA-256 checksums before updating database paths or removing legacy copies.\n'
              '5. Record every action in Logs/Application/migration.jsonl.\n\n'
              'Your active .cst container will remain in place and untouched.',
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(dialogContext, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(dialogContext, true),
              child: const Text('Backup & Organize'),
            ),
          ],
        ),
      );
      if (confirmed != true || !mounted) return;
    }

    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final res = await ref
          .read(mailRepositoryProvider)
          .migrateStorageLayout(dryRun: dryRun);
      if (!mounted) return;
      setState(() {
        _layoutMigrationResult = res;
        _layoutInspectionFuture = null;
        _storageUsageFuture = null;
        _backupStatusMessage = dryRun
            ? 'Dry run complete: ${res['planned_count'] ?? res['migrated_count'] ?? 0} attachment(s) ready to organize.'
            : 'Filesystem organization complete: ${res['migrated_count'] ?? 0} moved, ${res['failed_count'] ?? 0} failed.';
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'Filesystem migration failed: $e';
          _backupStatusMessage = _storageError;
        });
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _createCstStorage() async {
    final repo = ref.read(mailRepositoryProvider);
    final root = NativeMailService.instance.storageRoot ?? '';
    final defaultPath = root.isNotEmpty
        ? '$root${Platform.pathSeparator}Data${Platform.pathSeparator}vault_${DateTime.now().millisecondsSinceEpoch}.cst'
        : '';
    final pathCtrl = TextEditingController(text: defaultPath);
    final chosen = await showDialog<String>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Create new .cst storage'),
        content: SizedBox(
          width: 480,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'Enter a new .cst file path or folder. Existing .cst files are never overwritten.',
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: pathCtrl,
                      autofocus: true,
                      decoration: const InputDecoration(
                        labelText: 'New .cst file path or directory',
                        hintText: r'C:\Users\You\Documents\CELESTIAL Mail\Data\archive.cst',
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  OutlinedButton.icon(
                    onPressed: () async {
                      final dir = await repo.pickStorageDirectory();
                      if (dir != null && dir.trim().isNotEmpty) {
                        pathCtrl.text = dir.trim();
                      }
                    },
                    icon: const Icon(Icons.folder_open_outlined, size: 16),
                    label: const Text('Browse'),
                  ),
                ],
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
            onPressed: () => Navigator.pop(dialogContext, pathCtrl.text.trim()),
            child: const Text('Create .cst'),
          ),
        ],
      ),
    );
    pathCtrl.dispose();
    if (chosen == null || chosen.trim().isEmpty || !mounted) return;

    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final info = await repo.createCstStore(chosen);
      await _reloadAppAfterStorageSwitch();
      if (!mounted) return;
      setState(() {
        _storageUsageFuture = null;
        _storageInfoFuture = Future.value(info);
        _layoutInspectionFuture = null;
        _backupStatusMessage =
            'Created and activated encrypted CST v${info['format_version']} store at ${info['active_cst_path']}.';
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'Could not create .cst store: $e';
          _backupStatusMessage = _storageError;
        });
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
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
        _layoutInspectionFuture = null;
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

  Future<void> _restoreDatabase() async {
    final repo = ref.read(mailRepositoryProvider);
    final path = await NativeMailService.instance.pickLocalFile(
      title: 'Select .cst or .db backup file to restore',
      filter:
          'Celestial Storage (*.cst)\x00*.cst\x00SQLite Backups (*.db)\x00*.db\x00All files (*.*)\x00*.*\x00\x00',
    );
    if (path == null || path.trim().isEmpty || !mounted) return;
    final isCst = path.toLowerCase().endsWith('.cst');
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: Text(
          isCst ? 'Restore encrypted .cst backup?' : 'Restore legacy database backup?',
        ),
        content: Text(
          isCst
              ? 'This restores messages, folders, attachments, inline images, rules, contacts, calendars, tasks, and settings from the selected .cst container. '
                  'A verified pre-restore rollback .cst backup will be created automatically in Backups/ first.'
              : 'This replaces the current mail database from a legacy .db file. A rollback copy will be created first.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialogContext, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(dialogContext, true),
            child: const Text('Restore'),
          ),
        ],
      ),
    );
    if (confirmed != true) return;

    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      if (isCst) {
        final res = await repo.restoreCstStore(path);
        await _reloadAppAfterStorageSwitch();
        if (mounted) {
          _refreshStorageUi();
          setState(() {
            _backupStatusMessage =
                'Restored ${res['message_count']} messages and ${res['unique_blob_count']} unique blobs from verified .cst v${res['format_version']}.';
          });
        }
      } else {
        final rollback = await NativeMailService.instance.restoreDatabase(path);
        await _reloadAppAfterStorageSwitch();
        if (mounted) {
          _refreshStorageUi();
          setState(() {
            _backupStatusMessage =
                'Legacy database restored. Rollback copy: $rollback';
          });
        }
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'Restore failed: $e';
          _backupStatusMessage = _storageError;
        });
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _recoverFromCstBackup() async {
    final repo = ref.read(mailRepositoryProvider);
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Recover from verified .cst.bak?'),
        content: const Text(
          'This quarantines the current primary .cst file (never deleting it) and restores the last verified rolling backup (.cst.bak).',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialogContext, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(dialogContext, true),
            child: const Text('Recover'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() {
      _storageBusy = true;
      _storageError = null;
      _backupStatusMessage = null;
    });
    try {
      final res = await repo.recoverCstStore();
      await _reloadAppAfterStorageSwitch();
      if (mounted) {
        _refreshStorageUi();
        setState(() {
          _backupStatusMessage =
              'Recovered from .cst.bak (${res['message_count']} msgs). Quarantined file: ${res['quarantined_path']}';
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _storageError = 'Recovery failed: $e';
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
      if (mounted)
        setState(() => _backupStatusMessage = 'Storage migration failed: $e');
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
          if (s.containsKey('conversation_view'))
            _conversationView = s['conversation_view'] == 'true';
          if (s.containsKey('message_previews'))
            _messagePreviews = s['message_previews']!;
          if (s.containsKey('reply_behavior'))
            _replyBehavior = s['reply_behavior']!;
          if (s.containsKey('sync_interval'))
            _syncInterval = s['sync_interval']!;
          if (s.containsKey('signature')) _signature = s['signature']!;
          if (s.containsKey('undo_send_seconds')) {
            _undoSendSeconds = int.tryParse(s['undo_send_seconds']!) ?? 10;
          }
          if (s.containsKey('block_remote_images'))
            _blockRemoteImages = s['block_remote_images'] == 'true';
          if (s.containsKey('remote_image_policy'))
            _remoteImagePolicy = s['remote_image_policy']!;
          if (s.containsKey('block_tracking'))
            _blockTracking = s['block_tracking'] == 'true';
          if (s.containsKey('app_lock_timeout_minutes'))
            _appLockMinutes = s['app_lock_timeout_minutes']!;
          if (s.containsKey('speed_test_enabled'))
            _speedTestEnabled = s['speed_test_enabled'] == 'true';
          if (s.containsKey('speed_test_download_url'))
            _speedDownloadUrlCtrl.text = s['speed_test_download_url']!;
          if (s.containsKey('speed_test_upload_url'))
            _speedUploadUrlCtrl.text = s['speed_test_upload_url']!;
          if (s.containsKey('download_speed_limit')) {
            final bytes = int.tryParse(s['download_speed_limit']!) ?? 0;
            _downloadSpeedLimit = _speedLabelFromBytes(bytes);
            if (_downloadSpeedLimit == 'Custom' && bytes > 0) {
              _customSpeedLimitKBsCtrl.text = (bytes / 1024).round().toString();
            }
          }
          if (s.containsKey('auto_sync_enabled'))
            _autoSyncEnabled = s['auto_sync_enabled'] != 'false';
          if (s.containsKey('sync_on_startup'))
            _syncOnStartup = s['sync_on_startup'] != 'false';
          if (s.containsKey('download_mode'))
            _downloadMode = _downloadModeLabel(s['download_mode']!);
          if (s.containsKey('download_from_date'))
            _downloadFromDateCtrl.text = s['download_from_date']!;
          if (s.containsKey('headers_only'))
            _headersOnly = s['headers_only'] == 'true';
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
          if (s.containsKey('notify_new_mail'))
            _notifyNewMail = s['notify_new_mail'] != 'false';
          if (s.containsKey('notify_sync_errors'))
            _notifySyncErrors = s['notify_sync_errors'] != 'false';
          if (s.containsKey('notify_sound'))
            _notifySound = s['notify_sound'] != 'false';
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
                    child: _buildRightPanel(palette, themeSettings),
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
                  subtitle: 'How often CELESTIAL Mail checks for new messages',
                  value: _syncInterval,
                  items: const [
                    'Every 1 minute',
                    'Every 5 minutes',
                    'Every 10 minutes',
                    'Every 15 minutes',
                    'Every 30 minutes',
                    'Every 60 minutes',
                    'Manual only',
                  ],
                  onChanged: (val) {
                    if (val != null) {
                      setState(() => _syncInterval = val);
                      _updateSetting('sync_interval', val);
                      ref
                          .read(mailProvider.notifier)
                          .applySyncIntervalSetting(val);
                    }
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
                        final ok = await _updateSetting(
                          'max_messages_per_sync',
                          parsed.toString(),
                        );
                        if (ok && context.mounted) {
                          ScaffoldMessenger.of(context).showSnackBar(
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
                        final bytes = kbs * 1024;
                        final ok = await _updateSetting(
                          'download_speed_limit',
                          bytes.toString(),
                        );
                        await ref
                            .read(mailProvider.notifier)
                            .setDownloadSpeedLimit(bytes);
                        if (ok && context.mounted) {
                          ScaffoldMessenger.of(context).showSnackBar(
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
                  final openCredentials = () => showDialog<void>(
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
                                  try {
                                    await ref
                                        .read(mailProvider.notifier)
                                        .setAccountAutoSync(
                                          acc.id,
                                          !acc.autoSyncEnabled,
                                        );
                                  } catch (error) {
                                    if (context.mounted) {
                                      ScaffoldMessenger.of(
                                        context,
                                      ).showSnackBar(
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
                  'Applies automatically while CELESTIAL Mail is running.',
              value: _syncInterval,
              items: const [
                'Every 1 minute',
                'Every 5 minutes',
                'Every 10 minutes',
                'Every 15 minutes',
                'Every 30 minutes',
                'Every 60 minutes',
                'Manual only',
              ],
              onChanged: (val) async {
                if (val != null) {
                  setState(() => _syncInterval = val);
                  await _updateSetting('sync_interval', val);
                  ref.read(mailProvider.notifier).applySyncIntervalSetting(val);
                }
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
        return _SettingsCard(
          title: 'ABOUT CELESTIAL MAIL',
          palette: palette,
          children: [
            Row(
              crossAxisAlignment: CrossAxisAlignment.center,
              children: [
                ClipRRect(
                  borderRadius: BorderRadius.circular(14),
                  child: Image.asset(
                    'assets/images/CelestialMail_Logo_44x44.png',
                    width: 54,
                    height: 54,
                    fit: BoxFit.cover,
                  ),
                ),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'CELESTIAL Mail',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 18,
                          fontWeight: FontWeight.w700,
                          letterSpacing: -0.3,
                        ),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        'A private, local-first home for your email',
                        style: TextStyle(color: palette.muted, fontSize: 12.5),
                      ),
                      const SizedBox(height: 8),
                      Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 9,
                          vertical: 4,
                        ),
                        decoration: BoxDecoration(
                          color: palette.soft,
                          borderRadius: BorderRadius.circular(20),
                        ),
                        child: Text(
                          'Version 2.0.0+1',
                          style: TextStyle(
                            color: palette.textSecondary,
                            fontSize: 10.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ],
            ),
            const SizedBox(height: 6),
            Text(
              'Local-first Windows desktop mail client built with Flutter and Rust. Uses a single encrypted CelestialMail.cst v3 container (ChaCha20-Poly1305 with incremental delta frames), Windows Credential Manager (DPAPI) for passwords and credentials, and a native Rust IMAP/POP3/SMTP account engine.',
              style: TextStyle(
                color: palette.muted,
                fontSize: 12.5,
                height: 1.45,
              ),
            ),
            const SizedBox(height: 12),
            Text(
              'Published by Celestial Code Co. Legal information and open-source notices are available offline below.',
              style: TextStyle(color: palette.muted, fontSize: 12, height: 1.4),
            ),
            const SizedBox(height: 14),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                OutlinedButton.icon(
                  onPressed: () => showLicensePage(
                    context: context,
                    applicationName: 'CELESTIAL Mail 2.0',
                    applicationVersion: '2.0.0+1',
                  ),
                  icon: const Icon(Icons.menu_book_outlined, size: 16),
                  label: const Text('Open-source licenses'),
                ),
                OutlinedButton.icon(
                  onPressed: _showPrivacyPolicyDialog,
                  icon: const Icon(Icons.policy_outlined, size: 16),
                  label: const Text('Privacy Policy'),
                ),
                OutlinedButton.icon(
                  onPressed: _showTermsAndConditionsDialog,
                  icon: const Icon(Icons.description_outlined, size: 16),
                  label: const Text('Terms & Conditions'),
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
                  DropdownButtonFormField<int>(
                    value: selectedDelay,
                    dropdownColor: palette.surface,
                    decoration: InputDecoration(
                      border: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                    items: const [
                      DropdownMenuItem(
                        value: 0,
                        child: Text('Immediate (0 seconds)'),
                      ),
                      DropdownMenuItem(value: 5, child: Text('5 seconds')),
                      DropdownMenuItem(value: 10, child: Text('10 seconds')),
                      DropdownMenuItem(value: 30, child: Text('30 seconds')),
                    ],
                    onChanged: (v) {
                      if (v != null) setDialogState(() => selectedDelay = v);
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

  Widget _buildCstAndDiagnosticsCard(CelestialThemePalette palette) {
    final repo = ref.read(mailRepositoryProvider);
    final infoFuture = _storageInfoFuture ??= repo.getStorageInfo();
    return _SettingsCard(
      title: 'CELESTIAL STORAGE (.CST) & INTEGRITY DIAGNOSTICS',
      palette: palette,
      children: [
        Text(
          'Encrypted, deduplicated, versioned .cst container format (ChaCha20-Poly1305 AEAD + HKDF-SHA256 + SHA-256 verification). '
          'All messages, inline images, attachments, folders, rules, contacts, calendars, tasks, and settings commit atomically to the active .cst store.',
          style: TextStyle(color: palette.muted, fontSize: 12, height: 1.45),
        ),
        const SizedBox(height: 12),
        FutureBuilder<Map<String, dynamic>>(
          future: infoFuture,
          builder: (context, snapshot) {
            if (snapshot.hasError) {
              return Container(
                width: double.infinity,
                margin: const EdgeInsets.only(bottom: 12),
                padding: const EdgeInsets.all(12),
                decoration: BoxDecoration(
                  color: const Color(0xFFEF4444).withValues(alpha: 0.12),
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(
                    color: const Color(0xFFEF4444).withValues(alpha: 0.45),
                  ),
                ),
                child: Text(
                  'Storage error: ${snapshot.error}',
                  style: const TextStyle(color: Color(0xFFEF4444), fontSize: 12),
                ),
              );
            }
            if (!snapshot.hasData || snapshot.data!.isEmpty) {
              return const SizedBox.shrink();
            }
            final info = snapshot.data!;
            final lastErr = _storageError ?? info['last_error']?.toString();
            final cstActive = info['cst_active'] == true;
            final verified = info['verified'] == true;
            final legacyPreserved = info['legacy_sqlite_preserved'] == true;
            final sha = info['last_payload_sha256']?.toString() ?? 'pending';
            final shortSha = sha.length > 16 ? '${sha.substring(0, 16)}…' : sha;
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (lastErr != null && lastErr.isNotEmpty)
                  Container(
                    width: double.infinity,
                    margin: const EdgeInsets.only(bottom: 10),
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: const Color(0xFFEF4444).withValues(alpha: 0.12),
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: const Color(0xFFEF4444).withValues(alpha: 0.45),
                      ),
                    ),
                    child: Row(
                      children: [
                        const Icon(
                          Icons.error_outline_rounded,
                          size: 16,
                          color: Color(0xFFEF4444),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: SelectableText(
                            lastErr,
                            style: const TextStyle(
                              color: Color(0xFFEF4444),
                              fontSize: 12,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                Container(
                  width: double.infinity,
                  margin: const EdgeInsets.only(bottom: 12),
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(8),
                    border: Border.all(color: palette.border),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Icon(
                            verified
                                ? Icons.verified_user_outlined
                                : Icons.warning_amber_rounded,
                            size: 16,
                            color: verified
                                ? palette.statusOnline
                                : const Color(0xFFF59E0B),
                          ),
                          const SizedBox(width: 8),
                          Text(
                            cstActive
                                ? 'Active Storage: Encrypted CST v${info['format_version']} (${info['cipher']}) · ${verified ? 'Verified' : 'Unverified'}'
                                : 'Legacy SQLite Mode',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 6),
                      if (info['active_cst_path'] != null)
                        SelectableText(
                          'Active .cst container: ${info['active_cst_path']}',
                          style: TextStyle(
                            color: palette.accent,
                            fontSize: 11.5,
                          ),
                        ),
                      const SizedBox(height: 6),
                      Text(
                        'Container size: ${_formatStorageSize((info['file_size_bytes'] as num?)?.toInt() ?? 0)} · '
                        'Stored messages: ${info['stored_messages'] ?? info['message_count'] ?? 0} · '
                        'All Mail (excl. Trash/Spam): ${info['all_mail_messages'] ?? info['message_count'] ?? 0}\n'
                        'FTS indexed: ${info['fts_indexed_messages'] ?? 0} · '
                        'Pending index: ${info['pending_index_messages'] ?? 0} · '
                        'Index sync: ${(info['index_in_sync'] ?? true) == true ? 'OK' : 'Out of sync'}\n'
                        'Attachment records: ${info['attachment_count'] ?? 0} (downloaded: ${info['downloaded_attachment_count'] ?? 0}) · '
                        'Inline CIDs: ${info['inline_cid_count'] ?? 0} · '
                        'Unique blobs: ${info['unique_blob_count'] ?? 0} · '
                        'Attachment size: ${_formatStorageSize((info['attachment_storage_bytes'] as num?)?.toInt() ?? 0)} '
                        '(dedup saved ${_formatStorageSize((info['deduplicated_bytes_saved'] as num?)?.toInt() ?? 0)})\n'
                        'Delta frames: ${info['delta_frame_count'] ?? 0} (${_formatStorageSize((info['delta_bytes'] as num?)?.toInt() ?? 0)}) · '
                        'SHA-256: $shortSha · Last commit: ${info['last_commit_utc'] ?? 'N/A'}',
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 11.5,
                          height: 1.45,
                        ),
                      ),
                      if (legacyPreserved) ...[
                        const SizedBox(height: 4),
                        Text(
                          'Legacy SQLite preserved safely at ${info['legacy_sqlite_path']}'
                          '${info['pre_migration_backup_path'] != null ? ' (Pre-migration backup: ${info['pre_migration_backup_path']})' : ''}',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 11,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ],
            );
          },
        ),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            ElevatedButton.icon(
              onPressed: _storageBusy ? null : _createCstStorage,
              icon: const Icon(Icons.create_new_folder_outlined, size: 16),
              label: const Text('Create .cst Storage'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _openCstStorage,
              icon: const Icon(Icons.file_open_outlined, size: 16),
              label: const Text('Open .cst Storage'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _createDatabaseBackup,
              icon: const Icon(Icons.backup_outlined, size: 16),
              label: const Text('Create .cst Backup'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _restoreDatabase,
              icon: const Icon(Icons.restore_page_outlined, size: 16),
              label: const Text('Restore .cst Backup'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _recoverFromCstBackup,
              icon: const Icon(Icons.healing_outlined, size: 16),
              label: const Text('Recover from .cst.bak'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy
                  ? null
                  : () async {
                      try {
                        final backups = await repo.listCstBackups();
                        if (!mounted) return;
                        setState(() {
                          _backupStatusMessage = backups.isEmpty
                              ? 'No .cst backup files found in Backups/.'
                              : 'Found ${backups.length} .cst backup(s): ${backups.take(5).map((b) => b.split(RegExp(r'[\\/]')).last).join(', ')}';
                        });
                      } catch (e) {
                        if (mounted) {
                          setState(() {
                            _storageError = 'Could not list backups: $e';
                            _backupStatusMessage = _storageError;
                          });
                        }
                      }
                    },
              icon: const Icon(Icons.inventory_2_outlined, size: 16),
              label: const Text('List .cst Backups'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy
                  ? null
                  : () async {
                      final path = await repo.pickCstFile(
                        title: 'Select .cst file to validate',
                      );
                      if (path == null || path.trim().isEmpty) return;
                      setState(() {
                        _storageBusy = true;
                        _storageError = null;
                      });
                      try {
                        final rep = await repo.validateCstStore(path);
                        if (!mounted) return;
                        setState(() {
                          _storageBusy = false;
                          _backupStatusMessage =
                              '.cst v${rep['format_version']} validation: valid=${rep['valid']}, msgs=${rep['message_count']}, blobs=${rep['unique_blob_count']}, sha256=${rep['payload_sha256']}';
                        });
                      } catch (e) {
                        if (mounted) {
                          setState(() {
                            _storageBusy = false;
                            _storageError = 'CST validation failed: $e';
                            _backupStatusMessage = _storageError;
                          });
                        }
                      }
                    },
              icon: const Icon(Icons.verified_outlined, size: 16),
              label: const Text('Validate .cst File'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy
                  ? null
                  : () async {
                      setState(() {
                        _storageBusy = true;
                        _storageError = null;
                      });
                      try {
                        final res = await repo.migrateToCst();
                        if (!mounted) return;
                        _refreshStorageUi();
                        setState(() {
                          _storageBusy = false;
                          _backupStatusMessage =
                              'Verified & synced ${res['messages_migrated']} msgs & ${res['unique_blobs_written']} unique blobs to ${res['cst_path']} (backup: ${res['backup_sqlite_path']}).';
                        });
                      } catch (e) {
                        if (mounted) {
                          setState(() {
                            _storageBusy = false;
                            _storageError = 'Migration failed: $e';
                            _backupStatusMessage = _storageError;
                          });
                        }
                      }
                    },
              icon: const Icon(Icons.enhanced_encryption_outlined, size: 16),
              label: const Text('Export / Migrate .cst Snapshot'),
            ),
            OutlinedButton.icon(
              onPressed: () async {
                try {
                  final diag = await repo.getStorageDiagnostics();
                  if (mounted) setState(() => _storageDiagnostics = diag);
                } catch (e) {
                  if (mounted) {
                    setState(() => _storageError = 'Diagnostics failed: $e');
                  }
                }
              },
              icon: const Icon(Icons.analytics_outlined, size: 16),
              label: const Text('Run Storage Diagnostics'),
            ),
            OutlinedButton.icon(
              onPressed: () async {
                try {
                  final res = await repo.cleanupOrphanedFiles();
                  final diag = await repo.getStorageDiagnostics();
                  if (mounted) {
                    setState(() {
                      _storageDiagnostics = diag;
                      _backupStatusMessage =
                          'Cleaned ${res['removed_files']} orphaned file(s), freed ${res['freed_bytes']} bytes.';
                    });
                  }
                } catch (e) {
                  if (mounted) {
                    setState(() => _storageError = 'Cleanup failed: $e');
                  }
                }
              },
              icon: const Icon(Icons.cleaning_services_outlined, size: 16),
              label: const Text('Cleanup Orphaned Files'),
            ),
          ],
        ),
        if (_storageDiagnostics != null) ...[
          const SizedBox(height: 12),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: palette.soft,
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: palette.border),
            ),
            child: Text(
              'DB: ${_formatStorageSize((_storageDiagnostics!['database_bytes'] as num?)?.toInt() ?? 0)} · '
              'Attachments: ${_formatStorageSize((_storageDiagnostics!['attachments_bytes'] as num?)?.toInt() ?? 0)} · '
              '.cst Archives: ${_formatStorageSize((_storageDiagnostics!['cst_archives_bytes'] as num?)?.toInt() ?? 0)}\n'
              'Duplicate attachment groups: ${_storageDiagnostics!['duplicate_attachment_groups']} '
              '(reclaimable: ${_formatStorageSize((_storageDiagnostics!['duplicate_reclaimable_bytes'] as num?)?.toInt() ?? 0)}) · '
              'Orphaned files: ${(_storageDiagnostics!['orphaned_files'] as List<dynamic>? ?? const []).length} · '
              'Missing attachments: ${(_storageDiagnostics!['missing_attachment_ids'] as List<dynamic>? ?? const []).length} · '
              'Corrupted files: ${(_storageDiagnostics!['corrupted_files'] as List<dynamic>? ?? const []).length}',
              style: TextStyle(
                color: palette.textSecondary,
                fontSize: 12,
                height: 1.5,
              ),
            ),
          ),
        ],
      ],
    );
  }

  Widget _buildStorageCard(CelestialThemePalette palette) {
    final mailState = ref.watch(mailProvider);
    final storageService = NativeMailService.instance;
    final storageRoot = storageService.storageRoot;
    final usageFuture = _storageUsageFuture ??= storageRoot == null
        ? Future<StorageUsage>.error(
            StateError('Storage location is not initialized.'),
          )
        : storageService.getStorageUsage();
    final layoutFuture = _layoutInspectionFuture ??= ref
        .read(mailRepositoryProvider)
        .inspectStorageLayout();
    return _SettingsCard(
      title: 'STORAGE LOCATION',
      palette: palette,
      children: [
        Text(
          'Current storage directory',
          style: TextStyle(
            color: palette.text,
            fontSize: 13.5,
            fontWeight: FontWeight.w600,
          ),
        ),
        const SizedBox(height: 5),
        SelectableText(
          storageRoot ?? 'Storage location unavailable',
          style: TextStyle(color: palette.accent, fontSize: 12.5),
        ),
        if (Platform.isWindows &&
            storageRoot != null &&
            storageService.visibleDocumentsStoragePath != null &&
            storageService.visibleDocumentsStoragePath!.toLowerCase() !=
                storageRoot.toLowerCase()) ...[
          const SizedBox(height: 8),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
            decoration: BoxDecoration(
              color: palette.soft,
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: palette.border),
            ),
            child: Row(
              children: [
                Icon(Icons.info_outline_rounded, size: 15, color: palette.accent),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    'Windows Explorer "Documents" currently points to ${storageService.visibleDocumentsStoragePath}. Click "Open storage folder" to view the current folder or move it to Explorer Documents.',
                    style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
                  ),
                ),
                const SizedBox(width: 8),
                TextButton(
                  onPressed: _storageBusy
                      ? null
                      : () async {
                          final dest = storageService.visibleDocumentsStoragePath!;
                          setState(() {
                            _storageBusy = true;
                            _backupStatusMessage = null;
                          });
                          try {
                            final moved = await storageService.migrateStorage(dest);
                            if (mounted) {
                              setState(() {
                                _storageUsageFuture = null;
                                _backupStatusMessage =
                                    'Moved mail storage to $moved';
                              });
                            }
                          } catch (e) {
                            if (mounted) {
                              setState(() {
                                _backupStatusMessage = 'Move failed: $e';
                              });
                            }
                          } finally {
                            if (mounted) setState(() => _storageBusy = false);
                          }
                        },
                  child: const Text('Move to Documents'),
                ),
              ],
            ),
          ),
        ],
        const SizedBox(height: 14),
        FutureBuilder<StorageUsage>(
          future: usageFuture,
          builder: (context, snapshot) {
            if (snapshot.hasError) {
              return Text(
                'Could not read storage information: ${snapshot.error}',
                style: const TextStyle(color: Color(0xFFEF4444), fontSize: 12),
              );
            }
            if (!snapshot.hasData) {
              return const LinearProgressIndicator(minHeight: 2);
            }
            final usage = snapshot.data!;
            return Wrap(
              spacing: 22,
              runSpacing: 10,
              children: [
                _StorageMetric(
                  label: '.cst Store / DB',
                  value: _formatStorageSize(usage.databaseBytes),
                  palette: palette,
                ),
                _StorageMetric(
                  label: 'Attachments',
                  value: _formatStorageSize(usage.attachmentBytes),
                  palette: palette,
                ),
                _StorageMetric(
                  label: 'Available disk space',
                  value: _formatStorageSize(usage.availableBytes),
                  palette: palette,
                ),
              ],
            );
          },
        ),
        const SizedBox(height: 14),
        FutureBuilder<Map<String, dynamic>>(
          future: layoutFuture,
          builder: (context, snapshot) {
            if (!snapshot.hasData || snapshot.data!.isEmpty) {
              return const SizedBox.shrink();
            }
            final info = snapshot.data!;
            final cloud = Map<String, dynamic>.from(
              (info['cloud_sync'] as Map?) ?? const {},
            );
            final isCloud = cloud['is_cloud_synced'] == true;
            final provider = cloud['provider']?.toString() ?? 'Cloud Sync';
            final recommendation =
                cloud['recommendation']?.toString() ??
                r'Keep active storage on a local non-synced folder such as C:\CelestialMailData.';
            final dirsPresent =
                (info['directories_present'] as num?)?.toInt() ?? 0;
            final dirsExpected =
                (info['directories_expected'] as num?)?.toInt() ?? 30;
            final legacyAttachments =
                (info['legacy_attachment_files'] as num?)?.toInt() ?? 0;
            final duplicateGroups =
                (info['duplicate_file_groups'] as num?)?.toInt() ?? 0;
            final brokenRefs =
                (info['broken_attachment_refs'] as num?)?.toInt() ?? 0;
            final needsOrganize =
                legacyAttachments > 0 || dirsPresent < dirsExpected;
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (isCloud) ...[
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: const Color(0xFFF59E0B).withValues(alpha: 0.12),
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: const Color(0xFFF59E0B).withValues(alpha: 0.45),
                      ),
                    ),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        const Icon(
                          Icons.cloud_off_outlined,
                          size: 18,
                          color: Color(0xFFD97706),
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                'Cloud-synced storage detected ($provider)',
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 12.5,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                              const SizedBox(height: 3),
                              Text(
                                '${cloud['warning'] ?? 'Active database and .cst writes inside $provider can trigger file-lock conflicts and slower sync.'} '
                                'CELESTIAL Mail will never move your data silently. $recommendation',
                                style: TextStyle(
                                  color: palette.textSecondary,
                                  fontSize: 11.5,
                                  height: 1.4,
                                ),
                              ),
                            ],
                          ),
                        ),
                        const SizedBox(width: 8),
                        TextButton(
                          onPressed: _storageBusy
                              ? null
                              : _changeStorageLocation,
                          child: const Text('Choose local folder'),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(height: 10),
                ],
                if (legacyAttachments > 0) ...[
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: palette.soft,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: palette.border),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Legacy Attachment Migration · $legacyAttachments loose file(s) detected',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 12,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        const SizedBox(height: 4),
                        Text(
                          'Duplicate file groups: $duplicateGroups · Broken attachment refs: $brokenRefs',
                          style: TextStyle(
                            color: palette.textSecondary,
                            fontSize: 11.5,
                          ),
                        ),
                        const SizedBox(height: 10),
                        Wrap(
                          spacing: 8,
                          runSpacing: 8,
                          children: [
                            OutlinedButton.icon(
                              onPressed: _storageBusy
                                  ? null
                                  : () => _runLayoutMigration(dryRun: true),
                              icon: const Icon(Icons.preview_outlined, size: 15),
                              label: const Text('Preview Layout Migration'),
                            ),
                            OutlinedButton.icon(
                              onPressed: _storageBusy || !needsOrganize
                                  ? null
                                  : () => _runLayoutMigration(dryRun: false),
                              icon: const Icon(
                                Icons.folder_copy_outlined,
                                size: 15,
                              ),
                              label: const Text('Organize Filesystem Layout'),
                            ),
                          ],
                        ),
                        if (_layoutMigrationResult != null) ...[
                          const SizedBox(height: 8),
                          Text(
                            _layoutMigrationResult!['dry_run'] == true
                                ? 'Dry run: ${_layoutMigrationResult!['planned_count'] ?? 0} planned · ${_layoutMigrationResult!['skipped_count'] ?? 0} skipped · Backup required before write.'
                                : 'Migrated: ${_layoutMigrationResult!['migrated_count'] ?? 0} · Failed: ${_layoutMigrationResult!['failed_count'] ?? 0} · Backup: ${_layoutMigrationResult!['backup_path'] ?? 'none'}',
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 11.5,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ],
              ],
            );
          },
        ),
        const SizedBox(height: 14),
        Text(
          'Primary single-file store: CelestialMail.cst. '
          'Backups and exports are created only when explicitly requested. '
          'Passwords remain in Windows Credential Manager.',
          style: TextStyle(color: palette.muted, fontSize: 12, height: 1.4),
        ),
        const SizedBox(height: 14),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _changeStorageLocation,
              icon: const Icon(Icons.drive_file_move_outline, size: 16),
              label: const Text('Change storage location'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _openStorageFolder,
              icon: const Icon(Icons.folder_open_outlined, size: 16),
              label: const Text('Open storage folder'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _switchLocalProfile,
              icon: const Icon(Icons.switch_account_outlined, size: 16),
              label: const Text('Switch local profile'),
            ),
            OutlinedButton.icon(
              onPressed: _storageBusy ? null : _resetStorageData,
              style: OutlinedButton.styleFrom(
                foregroundColor: const Color(0xFFEF4444),
                side: const BorderSide(color: Color(0xFFEF4444)),
              ),
              icon: const Icon(Icons.delete_forever_outlined, size: 16),
              label: const Text('Reset'),
            ),
          ],
        ),
        if (_storageBusy) ...[
          const SizedBox(height: 10),
          const LinearProgressIndicator(minHeight: 2),
        ],
        if (_backupStatusMessage != null) ...[
          const SizedBox(height: 10),
          SelectableText(
            _backupStatusMessage!,
            style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
          ),
        ],
        const SizedBox(height: 12),
        Text(
          'Connected accounts: ${mailState.accounts.length} · All Mail (excl. Trash/Spam): ${mailState.mailboxCounts.allMailTotal}',
          style: TextStyle(color: palette.muted, fontSize: 12.5),
        ),
      ],
    );
  }

  Widget _buildBackupPanel(CelestialThemePalette palette) {
    final mailState = ref.watch(mailProvider);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _SettingsCard(
          title: 'IMPORT MAIL',
          palette: palette,
          children: [
            Text(
              'Import standard exported mail files (.eml, .mbox, .emlx). Proprietary eM Client databases are not read directly — export from eM Client as EML or MBOX first.',
              style: TextStyle(
                color: palette.muted,
                fontSize: 12.5,
                height: 1.4,
              ),
            ),
            const SizedBox(height: 12),
            ElevatedButton.icon(
              onPressed: () {
                showDialog(
                  context: context,
                  barrierColor: Colors.black.withValues(alpha: 0.6),
                  builder: (_) => const ImportWizardDialog(),
                );
              },
              icon: const Icon(Icons.move_to_inbox_rounded, size: 16),
              label: const Text('Open Import Wizard'),
            ),
          ],
        ),
        const SizedBox(height: 16),
        _SettingsCard(
          title: 'BACKUP & RESTORE (NON-SECRET SETTINGS)',
          palette: palette,
          children: [
            Text(
              'Export preferences and non-secret account configuration to JSON. Passwords and OAuth tokens stay encrypted inside Windows Credential Manager and are never exported.',
              style: TextStyle(
                color: palette.muted,
                fontSize: 12.5,
                height: 1.4,
              ),
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                ElevatedButton.icon(
                  onPressed: () async {
                    try {
                      final settings = await NativeMailService.instance
                          .getSettings();
                      final storageRoot =
                          NativeMailService.instance.storageRoot;
                      if (storageRoot == null) {
                        throw StateError(
                          'Storage location is not initialized.',
                        );
                      }
                      final dir = Directory('$storageRoot\\Exports');
                      await dir.create(recursive: true);
                      final outFile = File(
                        '${dir.path}\\celestial_mail_backup.json',
                      );
                      final payload = {
                        'exported_at': DateTime.now().toUtc().toIso8601String(),
                        'settings': settings,
                        'accounts': mailState.accounts
                            .map(
                              (a) => {
                                'id': a.id,
                                'email': a.emailAddress,
                                'display_name': a.displayName,
                                'provider': a.providerType.name,
                                'auth_mode': a.authMode.name,
                                'incoming_protocol': a.incomingProtocol,
                                'imap_host': a.imapHost,
                                'imap_port': a.imapPort,
                                'imap_ssl': a.imapSsl,
                                'smtp_host': a.smtpHost,
                                'smtp_port': a.smtpPort,
                                'smtp_ssl': a.smtpSsl,
                              },
                            )
                            .toList(),
                      };
                      await outFile.writeAsString(
                        const JsonEncoder.withIndent('  ').convert(payload),
                      );
                      if (mounted) {
                        setState(() {
                          _backupStatusMessage =
                              'Exported non-secret settings to ${outFile.path}';
                        });
                      }
                    } catch (e) {
                      if (mounted) {
                        setState(() {
                          _backupStatusMessage = 'Export failed: $e';
                        });
                      }
                    }
                  },
                  icon: const Icon(Icons.download_rounded, size: 16),
                  label: const Text('Export Settings Backup'),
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
                  ),
                ),
                const SizedBox(width: 12),
                OutlinedButton.icon(
                  onPressed: () async {
                    try {
                      final picked = await NativeMailService.instance
                          .pickLocalFile();
                      if (picked == null || picked.isEmpty) return;
                      final file = File(picked);
                      if (!await file.exists()) {
                        throw Exception('Selected backup file does not exist.');
                      }
                      final decoded = jsonDecode(
                        await file.readAsString(),
                      ) as Map<String, dynamic>;
                      final settingsMap =
                          decoded['settings'] as Map<String, dynamic>?;
                      if (settingsMap == null) {
                        throw Exception(
                          'Backup file does not contain a valid settings section.',
                        );
                      }
                      int restored = 0;
                      for (final entry in settingsMap.entries) {
                        // Never import credentials or vault keys from JSON backups
                        if (entry.key.contains('secret') ||
                            entry.key.contains('password') ||
                            entry.key.contains('token')) {
                          continue;
                        }
                        final val = entry.value.toString();
                        await NativeMailService.instance.setSetting(
                          entry.key,
                          val,
                        );
                        ref
                            .read(mailProvider.notifier)
                            .applyMailSetting(entry.key, val);
                        restored++;
                      }
                      await _loadSettings();
                      if (mounted) {
                        setState(() {
                          _backupStatusMessage =
                              'Restored $restored setting(s) from ${file.path}';
                        });
                      }
                    } catch (e) {
                      if (mounted) {
                        setState(() {
                          _backupStatusMessage = 'Restore failed: $e';
                        });
                      }
                    }
                  },
                  icon: Icon(
                    Icons.upload_file_rounded,
                    size: 16,
                    color: palette.text,
                  ),
                  label: Text(
                    'Restore Settings Backup',
                    style: TextStyle(color: palette.text),
                  ),
                  style: OutlinedButton.styleFrom(
                    side: BorderSide(color: palette.border),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(8),
                    ),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 12,
                    ),
                  ),
                ),
              ],
            ),
            if (_backupStatusMessage != null) ...[
              const SizedBox(height: 12),
              Text(
                _backupStatusMessage!,
                style: TextStyle(color: palette.text, fontSize: 12),
              ),
            ],
          ],
        ),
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
        Container(
          height: 34,
          padding: const EdgeInsets.symmetric(horizontal: 10),
          decoration: BoxDecoration(
            color: palette.hover,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border, width: 0.8),
          ),
          child: DropdownButtonHideUnderline(
            child: DropdownButton<String>(
              value: value,
              dropdownColor: palette.surface,
              icon: Icon(
                Icons.keyboard_arrow_down_rounded,
                size: 16,
                color: palette.muted,
              ),
              style: TextStyle(color: palette.text, fontSize: 12.5),
              onChanged: onChanged,
              items: items
                  .map((i) => DropdownMenuItem(value: i, child: Text(i)))
                  .toList(),
            ),
          ),
        ),
      ],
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
