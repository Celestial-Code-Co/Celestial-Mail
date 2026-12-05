import 'dart:ffi';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:window_manager/window_manager.dart';

import '../recovery/native_engine_inspector.dart';
import '../recovery/storage_inspector.dart';
import '../rust/native_mail_service.dart';
import '../theme/celestial_colors.dart';

enum StartupFailureCategory {
  nativeEngineLoading,
  nativeDllCompatibility,
  databaseOpening,
  storageMigration,
  credentialStorage,
  accountAuthentication,
  unknown,
}

StartupFailureCategory classifyStartupFailure(String error) {
  final message = error.toLowerCase();
  if (message.contains('credential') || message.contains('keyring')) {
    return StartupFailureCategory.credentialStorage;
  }
  if (message.contains('oauth') ||
      message.contains('authentication') ||
      message.contains('authorization')) {
    return StartupFailureCategory.accountAuthentication;
  }
  if (message.contains('migration')) {
    return StartupFailureCategory.storageMigration;
  }
  if (message.contains('sqlite') ||
      message.contains('database') ||
      message.contains('db init')) {
    return StartupFailureCategory.databaseOpening;
  }
  if (message.contains('incompatible') ||
      message.contains('stale') ||
      message.contains('symbol') ||
      message.contains('abi')) {
    return StartupFailureCategory.nativeDllCompatibility;
  }
  if (message.contains('native mail engine') ||
      message.contains('native engine') ||
      message.contains('.dll')) {
    return StartupFailureCategory.nativeEngineLoading;
  }
  return StartupFailureCategory.unknown;
}

class StartupRecoveryScreen extends StatelessWidget {
  final String error;
  final VoidCallback onRetry;
  final Future<void> Function() onRepairEngine;
  final Future<void> Function(String path) onOpenStorage;
  final Future<void> Function(String path) onActivateNativeEngine;
  final Future<void> Function() onCreateLocalProfile;
  final VoidCallback onCreateAccount;

  const StartupRecoveryScreen({
    super.key,
    required this.error,
    required this.onRetry,
    required this.onRepairEngine,
    required this.onOpenStorage,
    required this.onActivateNativeEngine,
    required this.onCreateLocalProfile,
    required this.onCreateAccount,
  });

  Future<void> _runAction(
    BuildContext context,
    Future<void> Function() action,
  ) async {
    try {
      await action();
    } catch (error) {
      if (!context.mounted) return;
      await _showMessage(context, 'Recovery action failed', error.toString());
    }
  }

  Future<void> _locateStorage(
    BuildContext context, {
    required bool recoveryMode,
  }) async {
    try {
      final path = await NativeMailService.instance.pickLocalDirectory();
      if (path == null || !context.mounted) return;
      final inspection = await StorageInspector.inspect(path);
      if (!context.mounted) return;
      final shouldOpen = await showDialog<bool>(
        context: context,
        builder: (context) => _StorageDetailsDialog(
          inspection: inspection,
          recoveryMode: recoveryMode,
          onCreateBackup: inspection.canOpen
              ? () async {
                  final destination = await NativeMailService.instance
                      .pickLocalDirectory();
                  if (destination == null) return null;
                  return StorageInspector.createDatabaseBackup(
                    inspection,
                    destination,
                  );
                }
              : null,
        ),
      );
      if (shouldOpen == true && inspection.canOpen && context.mounted) {
        await onOpenStorage(path);
      }
    } catch (error) {
      if (!context.mounted) return;
      await _showMessage(
        context,
        'Storage inspection failed',
        error.toString(),
      );
    }
  }

  Future<void> _locateNativeEngine(BuildContext context) async {
    try {
      final path = await NativeMailService.instance.pickLocalFile(
        title: 'Select a CELESTIAL Mail engine DLL',
      );
      if (path == null || !context.mounted) return;
      final inspection = await NativeEngineInspector.inspect(path);
      if (!context.mounted) return;
      final activate = await showDialog<bool>(
        context: context,
        builder: (context) =>
            _NativeEngineDetailsDialog(inspection: inspection),
      );
      if (activate == true && context.mounted) {
        await onActivateNativeEngine(path);
      }
    } catch (error) {
      if (!context.mounted) return;
      await _showMessage(
        context,
        'Native engine validation failed',
        error.toString(),
      );
    }
  }

  Future<void> _showTechnicalDetails(BuildContext context) async {
    final service = NativeMailService.instance;
    final enginePath = service.nativeEnginePath;
    final storagePath = service.expectedStoragePath;
    final details = <String>[
      'Error category: ${_categoryLabel(classifyStartupFailure(error))}',
      'Exact error: ${_redact(error)}',
      'Application version: 1.0.0+1 (pubspec.yaml; release builds may override)',
      'Expected architecture: ${Abi.current()}',
      'Native DLL path: ${enginePath ?? 'Not resolved'}',
      'Native engine version: ${enginePath == null ? 'Unknown' : 'ABI v1 required'}',
      'Storage path: ${storagePath ?? 'Not resolved'}',
    ];
    if (enginePath != null && File(enginePath).existsSync()) {
      final engine = await NativeEngineInspector.inspect(enginePath);
      details
        ..add('Detected DLL architecture: ${engine.architecture}')
        ..add(
          'Missing symbols: ${engine.missingSymbols.isEmpty ? 'None detected' : engine.missingSymbols.join(', ')}',
        )
        ..add(
          'Missing dependencies: ${engine.missingDependencies.isEmpty ? 'None detected' : engine.missingDependencies.join(', ')}',
        )
        ..add('ABI marker: ${engine.hasAbiMarker ? 'Present' : 'Missing'}');
      if (engine.error != null) {
        details.add('DLL inspection error: ${engine.error}');
      }
    } else {
      details.add('Detected DLL architecture: Not inspected');
      details.add('Missing symbols: Not inspected');
    }
    if (storagePath != null && Directory(storagePath).existsSync()) {
      final storage = await StorageInspector.inspect(storagePath);
      details
        ..add('Database status: ${storage.compatibility}')
        ..add('Database integrity: ${storage.integrity}')
        ..add('Database version: ${storage.databaseVersion ?? 'Unknown'}')
        ..add('Incomplete migration detected: ${storage.migrationIncomplete}');
    } else {
      details.add('Database status: Not inspected');
    }
    details.add(
      'Recommendation: ${_recommendation(classifyStartupFailure(error))}',
    );
    final report = _redact(details.join('\n'));
    if (!context.mounted) return;
    await showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: const Color(0xFF080808),
        title: const Text('Technical details'),
        content: SizedBox(
          width: 430,
          child: SingleChildScrollView(child: SelectableText(report)),
        ),
        actions: [
          TextButton(
            onPressed: () async {
              await Clipboard.setData(ClipboardData(text: report));
              if (!context.mounted) return;
              ScaffoldMessenger.of(context).showSnackBar(
                const SnackBar(content: Text('Diagnostic report copied.')),
              );
              Navigator.pop(context);
            },
            child: const Text('Copy Diagnostic Report'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Future<void> _showMigrationDetails(BuildContext context) =>
      _showMessage(context, 'Migration details', _redact(error));

  Future<void> _showMessage(
    BuildContext context,
    String title,
    String message,
  ) async {
    await showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: const Color(0xFF080808),
        title: Text(title),
        content: SizedBox(
          width: 410,
          child: SingleChildScrollView(child: SelectableText(message)),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  String _categoryLabel(StartupFailureCategory category) => switch (category) {
    StartupFailureCategory.nativeEngineLoading => 'Native engine loading',
    StartupFailureCategory.nativeDllCompatibility => 'Native DLL compatibility',
    StartupFailureCategory.databaseOpening => 'Database opening',
    StartupFailureCategory.storageMigration => 'Storage migration',
    StartupFailureCategory.credentialStorage => 'Credential storage',
    StartupFailureCategory.accountAuthentication => 'Account authentication',
    StartupFailureCategory.unknown => 'Startup',
  };

  String _recommendation(StartupFailureCategory category) => switch (category) {
    StartupFailureCategory.nativeEngineLoading ||
    StartupFailureCategory.nativeDllCompatibility => 'Repair the mail engine or install a compatible CELESTIAL Mail build. Existing storage is not changed.',
    StartupFailureCategory.databaseOpening => 'Use Locate Existing Mail Storage to inspect the database read-only. Do not delete or overwrite it.',
    StartupFailureCategory.storageMigration => 'Inspect the existing database and migration state before retrying. Original data is retained.',
    StartupFailureCategory.credentialStorage => 'Check Windows Credential Manager availability. No credential values are included in this report.',
    StartupFailureCategory.accountAuthentication => 'Resolve the account sign-in issue after the mail engine and local database are available.',
    StartupFailureCategory.unknown =>
      'Copy this report and share it with CELESTIAL Mail support.',
  };

  String _redact(String value) => value.replaceAllMapped(
    RegExp(
      r'(password|access[_ -]?token|refresh[_ -]?token|client[_ -]?secret|authorization code)\s*[:=]\s*["\x27]?[^"\x27,\s}]+',
      caseSensitive: false,
    ),
    (match) => '${match[1]}=[REDACTED]',
  );

  @override
  Widget build(BuildContext context) {
    final category = classifyStartupFailure(error);
    return Scaffold(
      backgroundColor: const Color(0xFF000000),
      body: Container(
        width: double.infinity,
        height: double.infinity,
        decoration: BoxDecoration(
          color: const Color(0xFF000000),
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: const Color(0xFF202020)),
        ),
        child: SingleChildScrollView(
          padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              DragToMoveArea(
                child: Row(
                  children: [
                    Image.asset(
                      'assets/images/CelestialMail_Logo_44x44.png',
                      width: 22,
                      height: 22,
                      fit: BoxFit.contain,
                    ),
                    const SizedBox(width: 8),
                    const Text(
                      'CELESTIAL Mail',
                      style: TextStyle(
                        color: Colors.white,
                        fontSize: 13.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    const Spacer(),
                    const Icon(Icons.error_outline, color: Color(0xFFEF4444)),
                  ],
                ),
              ),
              const SizedBox(height: 14),
              const Text(
                'CELESTIAL Mail could not finish starting.',
                textAlign: TextAlign.center,
                style: TextStyle(color: Colors.white, fontSize: 14),
              ),
              const SizedBox(height: 5),
              Text(
                '${_categoryLabel(category)}: ${_redact(error)}',
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                textAlign: TextAlign.center,
                style: const TextStyle(color: Color(0xFFA1A1AA), fontSize: 11),
              ),
              const SizedBox(height: 12),
              const _RecoverySectionTitle('GET STARTED'),
              Wrap(
                alignment: WrapAlignment.center,
                spacing: 8,
                runSpacing: 8,
                children: [
                  FilledButton.icon(
                    onPressed: () => _runAction(context, onRepairEngine),
                    icon: const Icon(Icons.build_circle_outlined, size: 16),
                    label: const Text('Repair Mail Engine'),
                  ),
                  OutlinedButton.icon(
                    onPressed: onRetry,
                    icon: const Icon(Icons.refresh_rounded, size: 16),
                    label: const Text('Retry Startup'),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              const _RecoverySectionTitle('EXISTING DATA'),
              Wrap(
                alignment: WrapAlignment.center,
                spacing: 7,
                runSpacing: 7,
                children: [
                  OutlinedButton.icon(
                    onPressed: () =>
                        _locateStorage(context, recoveryMode: false),
                    icon: const Icon(Icons.folder_open_outlined, size: 15),
                    label: const Text('Locate Existing Mail Storage'),
                  ),
                  OutlinedButton.icon(
                    onPressed: () =>
                        _locateStorage(context, recoveryMode: true),
                    icon: const Icon(Icons.manage_search_rounded, size: 15),
                    label: const Text('Open Existing Storage in Recovery Mode'),
                  ),
                  TextButton(
                    onPressed: () => _showMigrationDetails(context),
                    child: const Text('View Migration Details'),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              const _RecoverySectionTitle('ACCOUNT SETUP'),
              Center(
                child: OutlinedButton.icon(
                  onPressed: onCreateAccount,
                  icon: const Icon(Icons.person_add_alt_1, size: 15),
                  label: const Text('Create New Mail Account'),
                ),
              ),
              const SizedBox(height: 8),
              Material(
                color: Colors.transparent,
                child: Theme(
                  data: Theme.of(context).copyWith(
                    dividerColor: const Color(0xFF202020),
                    splashColor: Colors.transparent,
                    highlightColor: Colors.transparent,
                  ),
                  child: ExpansionTile(
                    tilePadding: EdgeInsets.zero,
                    childrenPadding: const EdgeInsets.only(bottom: 6),
                    title: const Text(
                      'Advanced recovery',
                      style: TextStyle(color: Color(0xFFA1A1AA), fontSize: 12),
                    ),
                    children: [
                      Wrap(
                        alignment: WrapAlignment.center,
                        spacing: 7,
                        runSpacing: 7,
                        children: [
                          OutlinedButton.icon(
                            onPressed: () => _locateNativeEngine(context),
                            icon: const Icon(
                              Icons.folder_open_outlined,
                              size: 15,
                            ),
                            label: const Text('Locate Native Engine DLL'),
                          ),
                          OutlinedButton.icon(
                            onPressed: () =>
                                _runAction(context, onCreateLocalProfile),
                            icon: const Icon(
                              Icons.add_to_drive_outlined,
                              size: 15,
                            ),
                            label: const Text('Create New Local Profile'),
                          ),
                          TextButton.icon(
                            onPressed: () => _runAction(
                              context,
                              () => _showTechnicalDetails(context),
                            ),
                            icon: const Icon(Icons.info_outline, size: 15),
                            label: const Text('View Technical Details'),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
              const SizedBox(height: 2),
              const Text(
                'Your existing mail data is never deleted automatically.',
                textAlign: TextAlign.center,
                style: TextStyle(color: Color(0xFF71717A), fontSize: 10.5),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _RecoverySectionTitle extends StatelessWidget {
  final String title;

  const _RecoverySectionTitle(this.title);

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 6),
    child: Text(
      title,
      textAlign: TextAlign.center,
      style: const TextStyle(
        color: Color(0xFF71717A),
        fontSize: 9.5,
        fontWeight: FontWeight.w600,
        letterSpacing: 0.8,
      ),
    ),
  );
}

class _StorageDetailsDialog extends StatelessWidget {
  final StorageInspection inspection;
  final bool recoveryMode;
  final Future<String?> Function()? onCreateBackup;

  const _StorageDetailsDialog({
    required this.inspection,
    required this.recoveryMode,
    required this.onCreateBackup,
  });

  String _formatSize(int bytes) {
    if (bytes < 1024) return '$bytes B';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
    if (bytes < 1024 * 1024 * 1024) {
      return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
  }

  @override
  Widget build(BuildContext context) {
    final rows = <String>[
      'Database: ${inspection.databasePath ?? 'Missing'}',
      'Compatibility: ${inspection.compatibility}',
      'Database version: ${inspection.databaseVersion ?? 'Unknown'}',
      'Accounts: ${inspection.accountCount ?? 'Unknown'}',
      'Messages: ${inspection.messageCount ?? 'Unknown'}',
      'Integrity: ${inspection.integrity}',
      'Attachments: ${inspection.attachmentsFound ? 'Detected' : 'Not found'}',
      'Archives/backups: ${inspection.archivesFound ? 'Detected' : 'Not found'}',
      'Storage size: ${_formatSize(inspection.storageBytes)}',
      'Migration staging: ${inspection.migrationIncomplete ? 'Incomplete migration detected' : 'No incomplete migration detected'}',
    ];
    if (inspection.accounts.isNotEmpty) {
      rows.add('Account addresses: ${inspection.accounts.join(', ')}');
    }
    if (inspection.folders.isNotEmpty) {
      rows.add('Folders: ${inspection.folders.join(', ')}');
    }
    return AlertDialog(
      backgroundColor: const Color(0xFF080808),
      title: Text(
        recoveryMode ? 'Read-only storage recovery' : 'Storage inspection',
      ),
      content: SizedBox(
        width: 440,
        child: SingleChildScrollView(
          child: SelectableText('${inspection.path}\n\n${rows.join('\n')}'),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: Text(recoveryMode ? 'Close' : 'Cancel'),
        ),
        if (inspection.canOpen)
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(
              recoveryMode ? 'Open in Recovery Mode' : 'Use This Storage',
            ),
          ),
        if (onCreateBackup != null)
          TextButton.icon(
            onPressed: () async {
              try {
                final backupPath = await onCreateBackup!();
                if (!context.mounted || backupPath == null) return;
                await showDialog<void>(
                  context: context,
                  builder: (context) => AlertDialog(
                    backgroundColor: const Color(0xFF080808),
                    title: const Text('Verified database backup created'),
                    content: SelectableText(
                      '$backupPath\n\nThis SQLite-safe backup contains the database only. Attachments remain in the original storage folder.',
                    ),
                    actions: [
                      TextButton(
                        onPressed: () => Navigator.pop(context),
                        child: const Text('Close'),
                      ),
                    ],
                  ),
                );
              } catch (error) {
                if (!context.mounted) return;
                await showDialog<void>(
                  context: context,
                  builder: (context) => AlertDialog(
                    backgroundColor: const Color(0xFF080808),
                    title: const Text('Database backup failed'),
                    content: SelectableText(error.toString()),
                    actions: [
                      TextButton(
                        onPressed: () => Navigator.pop(context),
                        child: const Text('Close'),
                      ),
                    ],
                  ),
                );
              }
            },
            icon: const Icon(Icons.backup_outlined),
            label: const Text('Create SQLite-safe database backup'),
          ),
      ],
    );
  }
}

class _NativeEngineDetailsDialog extends StatelessWidget {
  final NativeEngineInspection inspection;

  const _NativeEngineDetailsDialog({required this.inspection});

  @override
  Widget build(BuildContext context) {
    final rows = <String>[
      'File: ${inspection.path}',
      'Detected architecture: ${inspection.architecture}',
      'Expected architecture: ${Abi.current()}',
      'ABI v1 marker: ${inspection.hasAbiMarker ? 'Present' : 'Missing'}',
      'Missing symbols: ${inspection.missingSymbols.isEmpty ? 'None' : inspection.missingSymbols.join(', ')}',
      'Missing dependencies: ${inspection.missingDependencies.isEmpty ? 'None detected' : inspection.missingDependencies.join(', ')}',
      if (inspection.error != null) 'Inspection error: ${inspection.error}',
    ];
    return AlertDialog(
      backgroundColor: const Color(0xFF080808),
      title: Text(
        inspection.compatible
            ? 'Compatible engine detected'
            : 'Incompatible engine DLL',
      ),
      content: SizedBox(
        width: 440,
        child: SingleChildScrollView(
          child: SelectableText(
            '${rows.join('\n')}\n\nThe DLL was inspected as data only. It has not been loaded or executed.',
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: const Text('Close'),
        ),
        if (inspection.compatible)
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Validate Trust and Activate'),
          ),
      ],
    );
  }
}
