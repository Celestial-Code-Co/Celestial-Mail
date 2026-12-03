import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/auth/oauth_service.dart';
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
import '../mail/rules_dialog.dart';
import '../accounts/add_account_dialog.dart';
import '../accounts/sync_diagnostics_dialog.dart';
import '../import/import_wizard_dialog.dart';
import 'appearance_settings_tab.dart';

enum SettingsTab {
  general,
  appearance,
  mail,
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
  static final OAuthProviderDescriptor _googleOAuthDescriptor =
      OAuthService.descriptorFor(ProviderType.gmail)!;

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
  Future<StorageUsage>? _storageUsageFuture;
  bool _storageBusy = false;

  final TextEditingController _speedDownloadUrlCtrl = TextEditingController();
  final TextEditingController _speedUploadUrlCtrl = TextEditingController();
  final TextEditingController _customSpeedLimitKBsCtrl =
      TextEditingController();
  final TextEditingController _customMessageLimitCtrl = TextEditingController();
  final TextEditingController _downloadFromDateCtrl = TextEditingController();
  final TextEditingController _googleOAuthClientIdController =
      TextEditingController();
  final TextEditingController _googleOAuthClientSecretController =
      TextEditingController();
  bool _speedTestEnabled = false;
  bool _obscureGoogleOAuthClientSecret = true;
  bool _savingGoogleOAuthClientSecret = false;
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
        return SettingsTab.backup;
      case 'about':
        return SettingsTab.about;
      case 'mail':
        return SettingsTab.mail;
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

  Future<void> _createDatabaseBackup() async {
    setState(() {
      _storageBusy = true;
      _backupStatusMessage = null;
    });
    try {
      final path = await NativeMailService.instance.backupDatabase();
      if (mounted)
        setState(() => _backupStatusMessage = 'Database backup saved to $path');
    } catch (e) {
      if (mounted)
        setState(() => _backupStatusMessage = 'Database backup failed: $e');
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _exportCmaArchive() async {
    setState(() {
      _storageBusy = true;
      _backupStatusMessage = null;
    });
    try {
      final archive = await NativeMailService.instance.exportCmaArchive();
      if (mounted) {
        setState(() {
          _backupStatusMessage =
              'CELESTIAL archive saved to ${archive['path']} · '
              '${archive['message_count']} messages · '
              '${archive['file_count']} payload files';
        });
      }
    } catch (error) {
      if (mounted) {
        setState(() => _backupStatusMessage = 'Archive export failed: $error');
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _validateCmaArchive() async {
    final path = await NativeMailService.instance.pickLocalFile(
      title: 'Select a CELESTIAL Mail archive to validate',
    );
    if (path == null || path.trim().isEmpty || !mounted) return;
    setState(() {
      _storageBusy = true;
      _backupStatusMessage = null;
    });
    try {
      final archive = await NativeMailService.instance.validateCmaArchive(path);
      if (mounted) {
        setState(() {
          _backupStatusMessage =
              'Valid CELESTIAL archive v${archive['format_version']} · '
              '${archive['message_count']} messages · '
              '${archive['file_count']} payload files · '
              '${_formatStorageSize(archive['total_bytes'] as int? ?? 0)}';
        });
      }
    } catch (error) {
      if (mounted) {
        setState(
          () => _backupStatusMessage = 'Archive validation failed: $error',
        );
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _importCmaArchive() async {
    final path = await NativeMailService.instance.pickLocalFile(
      title: 'Select a CELESTIAL Mail archive to import',
    );
    if (path == null || path.trim().isEmpty || !mounted) return;
    setState(() {
      _storageBusy = true;
      _backupStatusMessage = null;
    });
    try {
      final result = await NativeMailService.instance.importCmaArchive(path);
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (mounted) {
        setState(() {
          _backupStatusMessage =
              'Archive imported to Local Mail Archive · '
              '${result['messages_imported']} messages · '
              '${result['messages_skipped']} duplicates skipped · '
              '${result['attachments_imported']} attachments';
        });
      }
    } catch (error) {
      if (mounted) {
        setState(() => _backupStatusMessage = 'Archive import failed: $error');
      }
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _restoreDatabase() async {
    final path = await NativeMailService.instance.pickLocalFile();
    if (path == null || path.trim().isEmpty || !mounted) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Restore database backup?'),
        content: const Text(
          'This replaces the current mail database. A rollback copy will be created first. '
          'The existing Attachments folder is retained; database backups do not contain attachment files.',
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
      _backupStatusMessage = null;
    });
    try {
      final rollback = await NativeMailService.instance.restoreDatabase(path);
      await ref.read(mailProvider.notifier).loadPersistedData();
      await ref.read(calendarProvider.notifier).initialize();
      if (mounted) {
        setState(() {
          _backupStatusMessage = 'Database restored. Rollback copy: $rollback';
          _storageUsageFuture = NativeMailService.instance.getStorageUsage();
        });
      }
    } catch (e) {
      if (mounted)
        setState(() => _backupStatusMessage = 'Database restore failed: $e');
    } finally {
      if (mounted) setState(() => _storageBusy = false);
    }
  }

  Future<void> _changeStorageLocation() async {
    final pathController = TextEditingController();
    final destination = await showDialog<String>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Change storage location'),
        content: SizedBox(
          width: 460,
          child: TextField(
            controller: pathController,
            autofocus: true,
            decoration: const InputDecoration(
              labelText: 'New empty storage directory',
              hintText: r'C:\Users\You\Documents\CELESTIAL Mail',
            ),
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
            child: const Text('Move data'),
          ),
        ],
      ),
    );
    pathController.dispose();
    if (destination == null || destination.trim().isEmpty || !mounted) return;

    setState(() {
      _storageBusy = true;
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
    _googleOAuthClientIdController.dispose();
    _googleOAuthClientSecretController.dispose();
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
          _googleOAuthClientIdController.text = OAuthService.resolveClientId(
            _googleOAuthDescriptor,
            s,
          );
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
          _settingsPersistenceError = 'Failed to load settings from SQLite: $e';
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

  Future<void> _saveGoogleOAuthClientId() async {
    final saved = await _updateSetting(
      _googleOAuthDescriptor.clientIdSettingKey,
      _googleOAuthClientIdController.text.trim(),
    );
    if (saved && mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Google OAuth Client ID saved')),
      );
    }
  }

  Future<void> _saveGoogleOAuthClientSecret() async {
    final secret = _googleOAuthClientSecretController.text.trim();
    if (secret.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Enter a Google OAuth Client Secret before saving.'),
        ),
      );
      return;
    }

    setState(() => _savingGoogleOAuthClientSecret = true);
    try {
      await NativeMailService.instance.setOAuthClientSecret(
        'oauth_client_secret.gmail',
        secret,
      );
      if (!mounted) return;
      _googleOAuthClientSecretController.clear();
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Google OAuth Client Secret saved')),
      );
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            backgroundColor: Colors.redAccent,
            content: Text('Failed to save Google OAuth Client Secret: $error'),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _savingGoogleOAuthClientSecret = false);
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
                        _CategoryItem(
                          label: 'Mail',
                          isSelected: _tab == SettingsTab.mail,
                          onTap: () => setState(() => _tab = SettingsTab.mail),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Accounts',
                          isSelected: _tab == SettingsTab.accounts,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.accounts),
                          palette: palette,
                        ),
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
                          label: 'Storage',
                          isSelected: _tab == SettingsTab.storage,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.storage),
                          palette: palette,
                        ),
                        _CategoryItem(
                          label: 'Backup & restore',
                          isSelected: _tab == SettingsTab.backup,
                          onTap: () =>
                              setState(() => _tab = SettingsTab.backup),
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

            _SettingsCard(
              title: 'MAIL RULES',
              palette: palette,
              children: const [RulesManagementPanel()],
            ),

            const SizedBox(height: 20),

            Text(
              'Changes are saved on this device. Provider-specific preferences may require a sync.',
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
                  onToggle: () {
                    final next = !_blockRemoteImages;
                    setState(() => _blockRemoteImages = next);
                    _updateSetting('block_remote_images', next.toString());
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
                  'Mail data is stored in the local SQLite database. The database is not encrypted by the app. Passwords and OAuth tokens are stored separately in Windows Credential Manager.',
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
                    label: const Text('Read draft Privacy Policy'),
                  ),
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
                    builder: (ctx) =>
                        _EditAccountCredentialsDialog(account: acc),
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
                      builder: (ctx) => const AddAccountDialog(),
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
            const SizedBox(height: 20),
            _SettingsCard(
              title: 'GOOGLE OAUTH CREDENTIALS',
              palette: palette,
              children: [
                _SettingsTextInputRow(
                  label: 'Google OAuth Client ID',
                  hintText: 'Paste Google OAuth Client ID',
                  controller: _googleOAuthClientIdController,
                  onSave: _saveGoogleOAuthClientId,
                  palette: palette,
                ),
                const SizedBox(height: 12),
                Row(
                  children: [
                    Expanded(
                      child: TextField(
                        controller: _googleOAuthClientSecretController,
                        obscureText: _obscureGoogleOAuthClientSecret,
                        style: TextStyle(color: palette.text, fontSize: 12.5),
                        decoration: InputDecoration(
                          labelText: 'Google OAuth Client Secret',
                          hintText: 'Paste Google OAuth Client Secret',
                          labelStyle: TextStyle(
                            color: palette.muted,
                            fontSize: 12,
                          ),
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
                          suffixIcon: IconButton(
                            tooltip: _obscureGoogleOAuthClientSecret
                                ? 'Show'
                                : 'Hide',
                            icon: Icon(
                              _obscureGoogleOAuthClientSecret
                                  ? Icons.visibility_off_rounded
                                  : Icons.visibility_rounded,
                              size: 18,
                              color: palette.muted,
                            ),
                            onPressed: () => setState(
                              () => _obscureGoogleOAuthClientSecret =
                                  !_obscureGoogleOAuthClientSecret,
                            ),
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    ElevatedButton(
                      onPressed: _savingGoogleOAuthClientSecret
                          ? null
                          : _saveGoogleOAuthClientSecret,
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
                        style: TextStyle(
                          fontSize: 12,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ],
        );

      case SettingsTab.backup:
        final mailState = ref.watch(mailProvider);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _SettingsCard(
              title: 'IMPORT FROM OTHER MAIL CLIENTS',
              palette: palette,
              children: [
                Text(
                  'Import accounts, folders, messages, contacts, and calendars from eM Client (read-only).',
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
                  label: const Text('Open Import Wizard (eM Client)'),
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
                            'exported_at': DateTime.now()
                                .toUtc()
                                .toIso8601String(),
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
                            throw Exception(
                              'Selected backup file does not exist.',
                            );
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
                const Divider(height: 28),
                Text(
                  'Native CELESTIAL Mail Archive (.cma)',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 13,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(height: 5),
                Text(
                  'Versioned USTAR archive with a SQLite snapshot and attachments. Not encrypted. Import adds messages to Local Mail Archive; credentials and app settings are never imported. Imported messages are searchable and browsable with your mail.',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 12,
                    height: 1.4,
                  ),
                ),
                const SizedBox(height: 12),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    ElevatedButton.icon(
                      onPressed: _storageBusy ? null : _exportCmaArchive,
                      icon: const Icon(Icons.archive_outlined, size: 16),
                      label: const Text('Export .cma Archive'),
                    ),
                    OutlinedButton.icon(
                      onPressed: _storageBusy ? null : _validateCmaArchive,
                      icon: const Icon(Icons.fact_check_outlined, size: 16),
                      label: const Text('Validate .cma Archive'),
                    ),
                    OutlinedButton.icon(
                      onPressed: _storageBusy ? null : _importCmaArchive,
                      icon: const Icon(Icons.move_to_inbox_outlined, size: 16),
                      label: const Text('Import .cma Archive'),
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

      case SettingsTab.storage:
        final mailState = ref.watch(mailProvider);
        final storageService = NativeMailService.instance;
        final storageRoot = storageService.storageRoot;
        final usageFuture = _storageUsageFuture ??= storageRoot == null
            ? Future<StorageUsage>.error(
                StateError('Storage location is not initialized.'),
              )
            : storageService.getStorageUsage();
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
            const SizedBox(height: 14),
            FutureBuilder<StorageUsage>(
              future: usageFuture,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return Text(
                    'Could not read storage information: ${snapshot.error}',
                    style: const TextStyle(
                      color: Color(0xFFEF4444),
                      fontSize: 12,
                    ),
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
                      label: 'Database',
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
            Text(
              'Data folders: Data, Attachments, Downloads, Imports, Exports, Backups. '
              'Passwords and OAuth tokens remain in Windows Credential Manager.',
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
                ElevatedButton.icon(
                  onPressed: _storageBusy ? null : _createDatabaseBackup,
                  icon: const Icon(Icons.backup_outlined, size: 16),
                  label: const Text('Back up database'),
                ),
                OutlinedButton.icon(
                  onPressed: _storageBusy ? null : _restoreDatabase,
                  icon: const Icon(Icons.restore_rounded, size: 16),
                  label: const Text('Restore database'),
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
              'Connected accounts: ${mailState.accounts.length} · Indexed messages (All Mail): ${mailState.mailboxCounts.allMailTotal}',
              style: TextStyle(color: palette.muted, fontSize: 12.5),
            ),
          ],
        );

      case SettingsTab.about:
        return _SettingsCard(
          title: 'ABOUT CELESTIAL MAIL',
          palette: palette,
          children: [
            Text(
              'CELESTIAL Mail (Flutter + Rust Engine)',
              style: TextStyle(
                color: palette.text,
                fontSize: 15,
                fontWeight: FontWeight.w700,
              ),
            ),
            const SizedBox(height: 6),
            Text(
              'Local-first Windows desktop mail client using SQLite persistence, Windows Credential Manager (DPAPI) for passwords and OAuth tokens, and native Rust IMAP/POP3/SMTP/XOAUTH2 networking.',
              style: TextStyle(
                color: palette.muted,
                fontSize: 12.5,
                height: 1.45,
              ),
            ),
            const SizedBox(height: 14),
            Text(
              'Project version: 1.0.0+1 (pubspec configuration; release builds may override it)',
              style: TextStyle(color: palette.textSecondary, fontSize: 12),
            ),
            const SizedBox(height: 6),
            Text(
              'Release channel, publisher, copyright notice, update service, and support link are not configured in this build.',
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
                    applicationName: 'CELESTIAL Mail',
                    applicationVersion: '1.0.0+1',
                  ),
                  icon: const Icon(Icons.menu_book_outlined, size: 16),
                  label: const Text('Open-source licenses'),
                ),
                OutlinedButton.icon(
                  onPressed: _showPrivacyPolicyDialog,
                  icon: const Icon(Icons.policy_outlined, size: 16),
                  label: const Text('Privacy Policy'),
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
    await showDialog<void>(
      context: context,
      builder: (dialogContext) {
        final palette = CelestialThemePalette.of(dialogContext);
        final sections = <(String, String)>[
          (
            'Review status',
            'Draft for release review. Revised 1 December 2026. Confirm these statements against the packaged release and its provider permissions before publishing this policy.',
          ),
          (
            'Data stored on this device',
            'Mail, account metadata, settings, synchronization diagnostics, calendar/task data, and any imported contacts are stored in the configured local storage folder at $storageRoot. Downloaded attachments are stored in its Attachments folder. Native .cma archives and compose ZIP files are written under Exports when you request them. The database and .cma archives are not encrypted by the app; ZIP creation does not upload files.',
          ),
          (
            'Credentials',
            'Account passwords and OAuth tokens are stored separately in Windows Credential Manager. Ordinary settings exports omit passwords and OAuth tokens.',
          ),
          (
            'Provider communication',
            'When you connect, synchronize, or send mail, CELESTIAL Mail exchanges the information needed for that operation with the mail provider and recipients you selected. Mail can use IMAP, POP3, SMTP, or provider APIs depending on the account. OAuth permissions are shown by the provider during sign-in and depend on the account features you use.',
          ),
          (
            'Remote message content',
            'Remote images and known tracking pixels are handled according to the saved privacy settings. Allowing remote images can disclose network information to the image host when a message is displayed.',
          ),
          (
            'Diagnostics, analytics, and AI',
            'No app analytics or crash-reporting service is configured in this source tree. This statement needs confirmation for each release build. No AI service is configured in this build. Local diagnostic records may be shown or exported by you for troubleshooting.',
          ),
          (
            'External services and user choices',
            'The app communicates with providers for the accounts you configure and may open provider sign-in pages in your browser. You can disconnect accounts and control remote-image behavior in the app. This draft does not describe provider-specific retention practices; consult each provider’s own privacy information.',
          ),
        ];

        return AlertDialog(
          backgroundColor: palette.content,
          title: Text(
            'Privacy Policy',
            style: TextStyle(color: palette.text, fontWeight: FontWeight.w700),
          ),
          content: SizedBox(
            width: 640,
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: palette.soft,
                      border: Border.all(color: palette.border),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Text(
                      'DRAFT — requires release review',
                      style: TextStyle(
                        color: palette.accent,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                  ),
                  const SizedBox(height: 14),
                  for (final section in sections) ...[
                    Text(
                      section.$1,
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 13,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    const SizedBox(height: 5),
                    Text(
                      section.$2,
                      style: TextStyle(
                        color: palette.textSecondary,
                        fontSize: 12,
                        height: 1.45,
                      ),
                    ),
                    const SizedBox(height: 14),
                  ],
                ],
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(dialogContext),
              child: const Text('Close'),
            ),
          ],
        );
      },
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
      case SettingsTab.accounts:
        return 'Accounts';
      case SettingsTab.privacy:
        return 'Privacy & security';
      case SettingsTab.notifications:
        return 'Notifications';
      case SettingsTab.shortcuts:
        return 'Keyboard shortcuts';
      case SettingsTab.storage:
        return 'Storage';
      case SettingsTab.backup:
        return 'Backup & restore';
      case SettingsTab.about:
        return 'About';
    }
  }

  String _getTabSubtitle(SettingsTab tab) {
    switch (tab) {
      case SettingsTab.mail:
        return 'Make your mail work the way you do.';
      case SettingsTab.appearance:
        return 'Customize colors, glass panels, and ambient vignettes.';
      case SettingsTab.privacy:
        return 'Review local data storage, provider communication, and privacy controls.';
      default:
        return 'Manage your preferences for CELESTIAL Mail.';
    }
  }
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
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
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

class _EditAccountCredentialsDialog extends ConsumerStatefulWidget {
  final EmailAccount account;
  const _EditAccountCredentialsDialog({required this.account});

  @override
  ConsumerState<_EditAccountCredentialsDialog> createState() =>
      _EditAccountCredentialsDialogState();
}

class _EditAccountCredentialsDialogState
    extends ConsumerState<_EditAccountCredentialsDialog> {
  late final TextEditingController _passwordController;
  late final TextEditingController _nameController;
  late final TextEditingController _imapHostController;
  late final TextEditingController _imapPortController;
  late final TextEditingController _smtpHostController;
  late final TextEditingController _smtpPortController;
  bool _imapSsl = true;
  bool _smtpSsl = true;
  bool _useOAuth = false;
  bool _isAuthorizingOAuth = false;
  OAuthCancellationToken? _oauthCancelToken;
  String? _oauthTokenJson;
  bool _obscure = true;
  bool _isSaving = false;
  bool _isTesting = false;
  String? _statusMessage;
  bool _isError = false;

  bool get _supportsOAuth =>
      OAuthService.supportsOAuth(widget.account.providerType);

  String get _effectiveManualAuthMode {
    final p = widget.account.providerType;
    if (p == ProviderType.gmail ||
        p == ProviderType.icloud ||
        p == ProviderType.yahoo) {
      return 'app_password';
    }
    return 'password';
  }

  @override
  void initState() {
    super.initState();
    _passwordController = TextEditingController();
    _nameController = TextEditingController(text: widget.account.displayName);
    _imapHostController = TextEditingController(
      text: widget.account.imapHost.isNotEmpty
          ? widget.account.imapHost
          : (widget.account.emailAddress.toLowerCase().endsWith('@gmail.com')
                ? 'imap.gmail.com'
                : ''),
    );
    _imapPortController = TextEditingController(
      text: '${widget.account.imapPort}',
    );
    _imapSsl = widget.account.imapSsl;
    _smtpHostController = TextEditingController(
      text: widget.account.smtpHost.isNotEmpty
          ? widget.account.smtpHost
          : (widget.account.emailAddress.toLowerCase().endsWith('@gmail.com')
                ? 'smtp.gmail.com'
                : ''),
    );
    _smtpPortController = TextEditingController(
      text: '${widget.account.smtpPort}',
    );
    _smtpSsl = widget.account.smtpSsl;
    _useOAuth = _supportsOAuth && widget.account.authMode == AuthMode.oauth2;
  }

  @override
  void dispose() {
    _oauthCancelToken?.cancel();
    _passwordController.dispose();
    _nameController.dispose();
    _imapHostController.dispose();
    _imapPortController.dispose();
    _smtpHostController.dispose();
    _smtpPortController.dispose();
    super.dispose();
  }

  Future<void> _handleOAuthReauthorize() async {
    final desc = OAuthService.descriptorFor(widget.account.providerType);
    if (desc == null) return;
    final settings = await NativeMailService.instance.getSettings();
    final clientId = OAuthService.resolveClientId(desc, settings);
    if (clientId.isEmpty) {
      setState(() {
        _statusMessage =
            '${desc.displayName} OAuth is not configured in this app build.';
        _isError = true;
      });
      return;
    }
    final cancelToken = OAuthCancellationToken();
    setState(() {
      _isAuthorizingOAuth = true;
      _oauthCancelToken = cancelToken;
      _statusMessage = null;
    });
    try {
      final vaultSecret =
          desc.supportsOptionalClientSecret && desc.clientSecretVaultKey != null
          ? await NativeMailService.instance.getOAuthClientSecret(
              desc.clientSecretVaultKey!,
            )
          : null;
      final clientSecret = OAuthService.resolveClientSecret(desc, vaultSecret);
      final result = await OAuthService.instance.authenticate(
        provider: widget.account.providerType,
        clientId: clientId,
        clientSecret: clientSecret.isNotEmpty ? clientSecret : null,
        loginHint: widget.account.emailAddress,
        scopeOverride: OAuthService.scopesForProvider(
          widget.account.providerType,
        ),
        cancellationToken: cancelToken,
      );
      if (mounted) {
        setState(() {
          _isAuthorizingOAuth = false;
          _oauthCancelToken = null;
          _oauthTokenJson = result.toCredentialJson();
          _statusMessage =
              'Browser OAuth sign-in succeeded. Test Connection or Save.';
          _isError = false;
        });
      }
    } on OAuthCancelledException {
      if (mounted) {
        setState(() {
          _isAuthorizingOAuth = false;
          _oauthCancelToken = null;
          _statusMessage = 'Browser authorization was cancelled.';
          _isError = true;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isAuthorizingOAuth = false;
          _oauthCancelToken = null;
          _statusMessage = e.toString().replaceFirst('Exception: ', '');
          _isError = true;
        });
      }
    }
  }

  Future<void> _handleTest() async {
    final secret = _useOAuth
        ? (_oauthTokenJson ?? '')
        : _passwordController.text.trim();
    final canTestSaved = secret.isEmpty && widget.account.hasCredentials;
    if (secret.isEmpty && !canTestSaved) {
      setState(() {
        _statusMessage = _useOAuth
            ? 'Click Sign in / Re-authorize in Browser first (no saved OAuth token found)'
            : 'Please enter a password to test';
        _isError = true;
      });
      return;
    }
    setState(() {
      _isTesting = true;
      _statusMessage = null;
    });
    try {
      final res = canTestSaved
          ? await NativeMailService.instance.testSavedAccount(
              accountId: widget.account.id,
              imapHost: _imapHostController.text.trim(),
              imapPort:
                  int.tryParse(_imapPortController.text.trim()) ??
                  widget.account.imapPort,
              imapSsl: _imapSsl,
              smtpHost: _smtpHostController.text.trim(),
              smtpPort:
                  int.tryParse(_smtpPortController.text.trim()) ??
                  widget.account.smtpPort,
              smtpSsl: _smtpSsl,
            )
          : await NativeMailService.instance.testConnection(
              email: widget.account.emailAddress,
              password: secret,
              incomingProtocol: widget.account.incomingProtocol,
              authMode: _useOAuth ? 'oauth2' : _effectiveManualAuthMode,
              imapHost: _imapHostController.text.trim(),
              imapPort:
                  int.tryParse(_imapPortController.text.trim()) ??
                  widget.account.imapPort,
              imapSsl: _imapSsl,
              smtpHost: _smtpHostController.text.trim(),
              smtpPort:
                  int.tryParse(_smtpPortController.text.trim()) ??
                  widget.account.smtpPort,
              smtpSsl: _smtpSsl,
            );
      if (mounted) {
        setState(() {
          _isTesting = false;
          _statusMessage = res;
          _isError = false;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isTesting = false;
          _statusMessage = e.toString().replaceFirst('Exception: ', '');
          _isError = true;
        });
      }
    }
  }

  Future<void> _handleSave() async {
    final secret = _useOAuth
        ? (_oauthTokenJson ?? '')
        : _passwordController.text.trim();
    if (!_useOAuth && secret.isEmpty && !widget.account.hasCredentials) {
      setState(() {
        _statusMessage = 'Password cannot be empty';
        _isError = true;
      });
      return;
    }
    if (_useOAuth &&
        secret.isEmpty &&
        widget.account.authMode != AuthMode.oauth2) {
      setState(() {
        _statusMessage =
            'Complete browser OAuth sign-in before switching to OAuth mode';
        _isError = true;
      });
      return;
    }
    setState(() {
      _isSaving = true;
      _statusMessage = null;
    });
    try {
      await NativeMailService.instance.updateAccount(
        id: widget.account.id,
        displayName: _nameController.text.trim(),
        password: secret.isNotEmpty ? secret : null,
        authMode: _useOAuth ? 'oauth2' : _effectiveManualAuthMode,
        imapHost: _imapHostController.text.trim(),
        imapPort:
            int.tryParse(_imapPortController.text.trim()) ??
            widget.account.imapPort,
        imapSsl: _imapSsl,
        smtpHost: _smtpHostController.text.trim(),
        smtpPort:
            int.tryParse(_smtpPortController.text.trim()) ??
            widget.account.smtpPort,
        smtpSsl: _smtpSsl,
      );
      // Reload mail provider data
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (mounted) {
        Navigator.of(context).pop();
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text(
              'Account settings saved in SQLite and Windows Credential Manager',
            ),
          ),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isSaving = false;
          _statusMessage = e.toString().replaceFirst('Exception: ', '');
          _isError = true;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final isGmail = widget.account.emailAddress.toLowerCase().endsWith(
      '@gmail.com',
    );

    return Dialog(
      backgroundColor: Colors.transparent,
      child: Container(
        width: 500,
        padding: const EdgeInsets.all(28),
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: palette.border, width: 1.0),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: 0.4),
              blurRadius: 32,
              offset: const Offset(0, 16),
            ),
          ],
        ),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Icon(Icons.vpn_key_rounded, size: 20, color: palette.accent),
                  const SizedBox(width: 10),
                  Text(
                    'Account Credentials',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 18,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  IconButton(
                    icon: Icon(
                      Icons.close_rounded,
                      size: 20,
                      color: palette.muted,
                    ),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              Text(
                widget.account.emailAddress,
                style: TextStyle(color: palette.muted, fontSize: 13),
              ),
              const SizedBox(height: 16),

              if (_supportsOAuth) ...[
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    ChoiceChip(
                      label: const Text('OAuth 2.0 (Browser)'),
                      selected: _useOAuth,
                      onSelected: (_) => setState(() {
                        _useOAuth = true;
                        _statusMessage = null;
                      }),
                    ),
                    ChoiceChip(
                      label: Text(
                        isGmail ? 'App Password (Manual)' : 'Password (Manual)',
                      ),
                      selected: !_useOAuth,
                      onSelected: (_) => setState(() {
                        _useOAuth = false;
                        _statusMessage = null;
                      }),
                    ),
                  ],
                ),
                const SizedBox(height: 12),
              ],

              if (_useOAuth) ...[
                const SizedBox(height: 10),
                Row(
                  children: [
                    ElevatedButton.icon(
                      onPressed: _isAuthorizingOAuth
                          ? null
                          : _handleOAuthReauthorize,
                      icon: _isAuthorizingOAuth
                          ? const SizedBox(
                              width: 14,
                              height: 14,
                              child: CircularProgressIndicator(
                                strokeWidth: 2,
                                color: Colors.white,
                              ),
                            )
                          : const Icon(Icons.open_in_browser_rounded, size: 16),
                      label: Text(
                        _isAuthorizingOAuth
                            ? 'Waiting for browser sign-in…'
                            : 'Reconnect Account',
                      ),
                      style: ElevatedButton.styleFrom(
                        backgroundColor: palette.accent,
                        foregroundColor: palette.actionText,
                        shape: RoundedRectangleBorder(
                          borderRadius: BorderRadius.circular(8),
                        ),
                      ),
                    ),
                    if (_isAuthorizingOAuth) ...[
                      const SizedBox(width: 10),
                      OutlinedButton(
                        onPressed: () {
                          _oauthCancelToken?.cancel();
                          setState(() {
                            _isAuthorizingOAuth = false;
                            _oauthCancelToken = null;
                            _statusMessage =
                                'Browser authorization was cancelled.';
                            _isError = true;
                          });
                        },
                        child: const Text('Cancel'),
                      ),
                    ],
                  ],
                ),
                const SizedBox(height: 12),
              ] else ...[
                if (isGmail)
                  Container(
                    margin: const EdgeInsets.only(bottom: 12),
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: palette.accent.withValues(alpha: 0.1),
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: palette.accent.withValues(alpha: 0.3),
                      ),
                    ),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Icon(
                          Icons.info_outline_rounded,
                          size: 16,
                          color: palette.accent,
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            'Manual App Password mode: generate a 16-character password at myaccount.google.com/apppasswords, or switch to OAuth 2.0 above.',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12,
                              height: 1.35,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),

                // Password Field
                TextField(
                  controller: _passwordController,
                  obscureText: _obscure,
                  style: TextStyle(color: palette.text, fontSize: 13),
                  decoration: InputDecoration(
                    labelText: isGmail
                        ? 'Google App Password (16 chars)'
                        : 'Password',
                    labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                    filled: true,
                    fillColor: palette.soft,
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(8),
                      borderSide: BorderSide(color: palette.border),
                    ),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(8),
                      borderSide: BorderSide(color: palette.border),
                    ),
                    suffixIcon: IconButton(
                      icon: Icon(
                        _obscure
                            ? Icons.visibility_off_rounded
                            : Icons.visibility_rounded,
                        size: 18,
                        color: palette.muted,
                      ),
                      onPressed: () => setState(() => _obscure = !_obscure),
                    ),
                  ),
                ),
                const SizedBox(height: 12),
              ],

              // Display Name
              TextField(
                controller: _nameController,
                style: TextStyle(color: palette.text, fontSize: 13),
                decoration: InputDecoration(
                  labelText: 'Display Name',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                  filled: true,
                  fillColor: palette.soft,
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

              const SizedBox(height: 12),

              // IMAP Server host, port, SSL
              Row(
                children: [
                  Expanded(
                    flex: 3,
                    child: TextField(
                      controller: _imapHostController,
                      style: TextStyle(color: palette.text, fontSize: 13),
                      decoration: InputDecoration(
                        labelText: widget.account.incomingProtocol == 'pop3'
                            ? 'POP3 Host'
                            : 'IMAP Host',
                        labelStyle: TextStyle(
                          color: palette.muted,
                          fontSize: 12,
                        ),
                        filled: true,
                        fillColor: palette.soft,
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
                  Expanded(
                    flex: 1,
                    child: TextField(
                      controller: _imapPortController,
                      style: TextStyle(color: palette.text, fontSize: 13),
                      decoration: InputDecoration(
                        labelText: 'Port',
                        labelStyle: TextStyle(
                          color: palette.muted,
                          fontSize: 12,
                        ),
                        filled: true,
                        fillColor: palette.soft,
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
                ],
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    flex: 3,
                    child: TextField(
                      controller: _smtpHostController,
                      style: TextStyle(color: palette.text, fontSize: 13),
                      decoration: InputDecoration(
                        labelText: 'SMTP Host',
                        labelStyle: TextStyle(
                          color: palette.muted,
                          fontSize: 12,
                        ),
                        filled: true,
                        fillColor: palette.soft,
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
                  Expanded(
                    flex: 1,
                    child: TextField(
                      controller: _smtpPortController,
                      style: TextStyle(color: palette.text, fontSize: 13),
                      decoration: InputDecoration(
                        labelText: 'Port',
                        labelStyle: TextStyle(
                          color: palette.muted,
                          fontSize: 12,
                        ),
                        filled: true,
                        fillColor: palette.soft,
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
                ],
              ),
              const SizedBox(height: 6),
              Row(
                children: [
                  Checkbox(
                    value: _imapSsl,
                    onChanged: (v) => setState(() => _imapSsl = v ?? true),
                  ),
                  Text(
                    'Incoming SSL/TLS',
                    style: TextStyle(color: palette.muted, fontSize: 11.5),
                  ),
                  const SizedBox(width: 16),
                  Checkbox(
                    value: _smtpSsl,
                    onChanged: (v) => setState(() => _smtpSsl = v ?? true),
                  ),
                  Text(
                    'SMTP SSL/TLS',
                    style: TextStyle(color: palette.muted, fontSize: 11.5),
                  ),
                ],
              ),

              if (_statusMessage != null) ...[
                const SizedBox(height: 12),
                Container(
                  padding: const EdgeInsets.all(10),
                  decoration: BoxDecoration(
                    color: (_isError ? Colors.redAccent : Colors.green)
                        .withValues(alpha: 0.1),
                    borderRadius: BorderRadius.circular(8),
                    border: Border.all(
                      color: (_isError ? Colors.redAccent : Colors.green)
                          .withValues(alpha: 0.3),
                    ),
                  ),
                  child: Row(
                    children: [
                      Icon(
                        _isError
                            ? Icons.error_outline_rounded
                            : Icons.check_circle_outline_rounded,
                        size: 16,
                        color: _isError ? Colors.redAccent : Colors.green,
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          _statusMessage!,
                          style: TextStyle(
                            color: _isError ? Colors.redAccent : Colors.green,
                            fontSize: 12,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
              ],

              const SizedBox(height: 20),

              Wrap(
                alignment: WrapAlignment.end,
                spacing: 8,
                runSpacing: 8,
                children: [
                  OutlinedButton.icon(
                    onPressed: (_isTesting || _isSaving) ? null : _handleTest,
                    icon: _isTesting
                        ? const SizedBox(
                            width: 12,
                            height: 12,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Icon(Icons.network_check_rounded, size: 14),
                    label: const Text(
                      'Test Connection',
                      style: TextStyle(fontSize: 12),
                    ),
                    style: OutlinedButton.styleFrom(
                      side: BorderSide(color: palette.border),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 14,
                        vertical: 12,
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text(
                      'Cancel',
                      style: TextStyle(color: palette.muted),
                    ),
                  ),
                  ElevatedButton(
                    onPressed: (_isTesting || _isSaving) ? null : _handleSave,
                    style: ElevatedButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                      padding: const EdgeInsets.symmetric(
                        horizontal: 18,
                        vertical: 12,
                      ),
                    ),
                    child: _isSaving
                        ? const SizedBox(
                            width: 14,
                            height: 14,
                            child: CircularProgressIndicator(
                              strokeWidth: 2,
                              color: Colors.white,
                            ),
                          )
                        : const Text(
                            'Save Credentials',
                            style: TextStyle(
                              fontWeight: FontWeight.w600,
                              fontSize: 13,
                            ),
                          ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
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
