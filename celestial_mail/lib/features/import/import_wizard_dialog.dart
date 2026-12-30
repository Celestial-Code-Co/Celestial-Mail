import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/import/mail_client_importer.dart';
import '../../core/import/universal_mail_importer.dart';
import '../../core/models/sync_status.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../calendar/calendar_provider.dart';
import '../mail/mail_provider.dart';

class ImportWizardDialog extends ConsumerStatefulWidget {
  const ImportWizardDialog({super.key});

  @override
  ConsumerState<ImportWizardDialog> createState() => _ImportWizardDialogState();
}

class _ImportWizardDialogState extends ConsumerState<ImportWizardDialog> {
  final List<MailClientImporter> _importers = UniversalImportKind.values
      .where((k) => k != UniversalImportKind.emClient)
      .map(UniversalMailImporter.new)
      .toList();
  late MailClientImporter _selectedImporter = _importers.first;

  final TextEditingController _pathCtrl = TextEditingController();
  List<String> _detectedPaths = [];
  bool _isScanning = false;
  bool _isImporting = false;
  ImportPreview? _preview;
  ImportProgress? _progress;
  ImportSummary? _summary;
  String? _error;
  ImportCancellationToken? _cancelToken;

  bool _importAccounts = true;
  bool _importFoldersAndMail = true;
  bool _importContacts = true;
  bool _importCalendars = true;
  bool _importSettings = false;

  @override
  void initState() {
    super.initState();
    _detectPaths();
  }

  @override
  void dispose() {
    _pathCtrl.dispose();
    super.dispose();
  }

  Future<void> _detectPaths() async {
    setState(() {
      _isScanning = true;
      _detectedPaths = [];
      _preview = null;
      _error = null;
      _pathCtrl.clear();
    });
    try {
      final paths = await _selectedImporter.detectDataPaths();
      if (!mounted) return;
      setState(() {
        _isScanning = false;
        _detectedPaths = paths;
        if (paths.isNotEmpty) _pathCtrl.text = paths.first;
      });
      if (_pathCtrl.text.trim().isNotEmpty) await _scanPreview();
    } catch (e) {
      if (mounted) {
        setState(() {
          _isScanning = false;
          _error = 'Could not detect source data: $e';
        });
      }
    }
  }

  Future<void> _scanPreview() async {
    final path = _pathCtrl.text.trim();
    if (path.isEmpty) {
      setState(() => _error = 'Select or enter a source path first.');
      return;
    }
    setState(() {
      _isScanning = true;
      _error = null;
      _preview = null;
      _summary = null;
    });
    try {
      final preview = await _selectedImporter.scanPreview(path);
      if (!mounted) return;
      setState(() {
        _isScanning = false;
        _preview = preview;
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _isScanning = false;
          _error = 'Scan failed: $e';
        });
      }
    }
  }

  Future<void> _browseFolder() async {
    final picked = await NativeMailService.instance.pickLocalDirectory();
    if (picked == null || picked.trim().isEmpty || !mounted) return;
    _pathCtrl.text = picked;
    await _scanPreview();
  }

  Future<void> _browseFile() async {
    final picked = await NativeMailService.instance.pickLocalFile(
      title: 'Select an EML or MBOX file',
    );
    if (picked == null || picked.trim().isEmpty || !mounted) return;
    _pathCtrl.text = picked;
    await _scanPreview();
  }

  Future<void> _startImport() async {
    final path = _pathCtrl.text.trim();
    if (path.isEmpty) return;

    final token = ImportCancellationToken();
    setState(() {
      _cancelToken = token;
      _isImporting = true;
      _error = null;
      _summary = null;
      _progress = const ImportProgress(
        stage: 'Starting import…',
        processed: 0,
        total: 0,
      );
    });

    try {
      final ImportSummary summary;
      if (_selectedImporter.id == UniversalImportKind.imap.name) {
        final accountId = path.split('|').first;
        if (ref.read(mailProvider).isSyncing) {
          throw StateError(
            'Wait for the current synchronization to finish before retrying.',
          );
        }
        await ref
            .read(mailProvider.notifier)
            .triggerSendReceive(accountId: accountId);
        final state = ref.read(mailProvider);
        summary = ImportSummary(
          messagesImported: state.syncRetrievedCount,
          messagesFailed: state.syncErrors.length,
          errors: state.syncErrors,
          cancelled: state.syncConnectionState == SyncConnectionState.cancelled,
        );
      } else {
        summary = await _selectedImporter.runImport(
          sourcePath: path,
          selection: ImportSelection(
            importAccounts: _importAccounts,
            importFoldersAndMail: _importFoldersAndMail,
            importContacts: _importContacts,
            importCalendars: _importCalendars,
            importSettings: _importSettings,
          ),
          onProgress: (p) {
            if (mounted) setState(() => _progress = p);
          },
          cancelToken: token,
        );
      }

      await ref.read(mailProvider.notifier).loadPersistedData();
      await ref.read(calendarProvider.notifier).initialize();

      if (mounted) {
        setState(() {
          _isImporting = false;
          _summary = summary;
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() {
          _isImporting = false;
          _error = 'Import failed: $e';
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final isImap = _selectedImporter.id == UniversalImportKind.imap.name;
    final syncState = ref.watch(mailProvider);
    final importHasIssues =
        _summary != null &&
        (_summary!.cancelled ||
            _summary!.messagesFailed > 0 ||
            _summary!.errors.isNotEmpty);
    return Dialog(
      backgroundColor: Colors.transparent,
      child: Container(
        width: 580,
        constraints: const BoxConstraints(maxHeight: 760),
        padding: const EdgeInsets.all(24),
        decoration: BoxDecoration(
          color: palette.surface,
          borderRadius: BorderRadius.circular(18),
          border: Border.all(color: palette.border),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: 0.45),
              blurRadius: 30,
              offset: const Offset(0, 14),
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
                  Icon(
                    Icons.move_to_inbox_rounded,
                    color: palette.accent,
                    size: 22,
                  ),
                  const SizedBox(width: 10),
                  Text(
                    'Import from Another Mail Application',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 17,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  IconButton(
                    icon: Icon(
                      Icons.close_rounded,
                      color: palette.muted,
                      size: 20,
                    ),
                    onPressed: _isImporting
                        ? null
                        : () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              Text(
                _selectedImporter.description,
                style: TextStyle(color: palette.muted, fontSize: 12),
              ),
              const SizedBox(height: 16),

              // Client selector
              DropdownButtonFormField<MailClientImporter>(
                initialValue: _selectedImporter,
                decoration: InputDecoration(
                  labelText: 'Source mail client',
                  labelStyle: TextStyle(color: palette.muted, fontSize: 12),
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
                items: _importers
                    .map(
                      (imp) => DropdownMenuItem(
                        value: imp,
                        child: Text(imp.clientName),
                      ),
                    )
                    .toList(),
                onChanged: _isImporting
                    ? null
                    : (v) {
                        if (v == null) return;
                        setState(() => _selectedImporter = v);
                        _detectPaths();
                      },
              ),
              const SizedBox(height: 12),

              // Detected paths or manual path
              if (_detectedPaths.isNotEmpty) ...[
                Text(
                  'Detected data locations:',
                  style: TextStyle(color: palette.muted, fontSize: 11.5),
                ),
                const SizedBox(height: 6),
                Wrap(
                  spacing: 8,
                  runSpacing: 6,
                  children: _detectedPaths.map((p) {
                    return ChoiceChip(
                      label: Text(
                        isImap ? p.split('|').last : p,
                        style: const TextStyle(fontSize: 11),
                        overflow: TextOverflow.ellipsis,
                      ),
                      selected: _pathCtrl.text == p,
                      onSelected: _isImporting
                          ? null
                          : (_) {
                              _pathCtrl.text = p;
                              _scanPreview();
                            },
                    );
                  }).toList(),
                ),
                const SizedBox(height: 10),
              ],

              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: _pathCtrl,
                      enabled: !_isImporting && !isImap,
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                      onChanged: (_) {
                        setState(() {
                          _preview = null;
                          _summary = null;
                        });
                      },
                      decoration: InputDecoration(
                        labelText: isImap
                            ? 'Configured IMAP account'
                            : 'File or data folder path',
                        hintText: isImap
                            ? 'Select a configured IMAP account'
                            : r'C:\Users\...\Mail Data',
                        border: OutlineInputBorder(
                          borderRadius: BorderRadius.circular(10),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  if (!isImap) ...[
                    OutlinedButton(
                      onPressed: _isImporting ? null : _browseFolder,
                      child: const Text('Folder…'),
                    ),
                    const SizedBox(width: 6),
                    OutlinedButton(
                      onPressed: _isImporting ? null : _browseFile,
                      child: const Text('File…'),
                    ),
                    const SizedBox(width: 6),
                  ],
                  const SizedBox(width: 8),
                  ElevatedButton(
                    onPressed: _isImporting || _isScanning
                        ? null
                        : _scanPreview,
                    child: Text(_isScanning ? 'Scanning…' : 'Scan'),
                  ),
                ],
              ),

              if (_error != null) ...[
                const SizedBox(height: 12),
                Text(
                  _error!,
                  style: const TextStyle(color: Colors.redAccent, fontSize: 12),
                ),
              ],

              if (_preview != null) ...[
                const SizedBox(height: 16),
                Container(
                  padding: const EdgeInsets.all(14),
                  decoration: BoxDecoration(
                    color: palette.glassTint,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(color: palette.border),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Preview (${_preview!.clientName})',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 13.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      const SizedBox(height: 8),
                      if (!isImap && _preview!.accountCount > 0)
                        CheckboxListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          value: _importAccounts,
                          onChanged: _isImporting
                              ? null
                              : (v) =>
                                    setState(() => _importAccounts = v ?? true),
                          title: Text(
                            'Accounts (${_preview!.accountCount})',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      if (!isImap &&
                          (_preview!.folderCount > 0 ||
                              _preview!.messageCount > 0))
                        CheckboxListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          value: _importFoldersAndMail,
                          onChanged: _isImporting
                              ? null
                              : (v) => setState(
                                  () => _importFoldersAndMail = v ?? true,
                                ),
                          title: Text(
                            'Folders & Messages (${_preview!.folderCount} folders, ${_preview!.messageCount} messages)',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      if (_preview!.contactCount > 0)
                        CheckboxListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          value: _importContacts,
                          onChanged: _isImporting
                              ? null
                              : (v) =>
                                    setState(() => _importContacts = v ?? true),
                          title: Text(
                            'Contacts (${_preview!.contactCount})',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      if (_preview!.calendarEventCount > 0)
                        CheckboxListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          value: _importCalendars,
                          onChanged: _isImporting
                              ? null
                              : (v) => setState(
                                  () => _importCalendars = v ?? true,
                                ),
                          title: Text(
                            'Calendar events (${_preview!.calendarEventCount})',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        ),
                      if (_preview!.settingsAvailable)
                        CheckboxListTile(
                          dense: true,
                          contentPadding: EdgeInsets.zero,
                          value: _importSettings,
                          onChanged: _isImporting
                              ? null
                              : (v) => setState(
                                  () => _importSettings = v ?? false,
                                ),
                          title: Text(
                            'Application settings',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                            ),
                          ),
                        )
                      else
                        Padding(
                          padding: const EdgeInsets.only(top: 5),
                          child: Text(
                            'Settings and credentials are not imported from this source.',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                        ),
                      for (final w in _preview!.warnings)
                        Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: Text(
                            w,
                            style: const TextStyle(
                              color: Colors.amber,
                              fontSize: 11.5,
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ],

              if (_isImporting && _progress != null) ...[
                const SizedBox(height: 14),
                Text(
                  isImap ? syncState.syncStatus : _progress!.stage,
                  style: TextStyle(color: palette.muted, fontSize: 12),
                ),
                const SizedBox(height: 6),
                LinearProgressIndicator(value: _progress!.fraction),
              ],

              if (_summary != null) ...[
                const SizedBox(height: 14),
                Container(
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(
                    color: (importHasIssues ? Colors.amber : Colors.green)
                        .withValues(alpha: 0.14),
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(
                      color:
                          (importHasIssues
                                  ? Colors.amberAccent
                                  : Colors.greenAccent)
                              .withValues(alpha: 0.4),
                    ),
                  ),
                  child: Text(
                    _summary!.cancelled
                        ? 'Import cancelled.'
                        : isImap
                        ? 'Synchronization completed: ${_summary!.messagesImported} new messages, ${_summary!.messagesFailed} errors.'
                        : 'Imported ${_summary!.foldersImported} folders and ${_summary!.messagesImported} messages; ${_summary!.messagesSkipped} skipped, ${_summary!.messagesFailed} failed.',
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                  ),
                ),
                if (_summary!.errors.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      _summary!.errors.take(5).join('\n'),
                      maxLines: 5,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(color: Colors.amber, fontSize: 11),
                    ),
                  ),
              ],

              const SizedBox(height: 18),
              Row(
                mainAxisAlignment: MainAxisAlignment.end,
                children: [
                  if (_isImporting)
                    TextButton(
                      onPressed: () {
                        _cancelToken?.cancel();
                        if (isImap) {
                          ref.read(mailProvider.notifier).cancelSync();
                        }
                      },
                      child: const Text(
                        'Cancel Import',
                        style: TextStyle(color: Colors.redAccent),
                      ),
                    )
                  else
                    TextButton(
                      onPressed: () => Navigator.of(context).pop(),
                      child: const Text('Close'),
                    ),
                  const SizedBox(width: 10),
                  ElevatedButton.icon(
                    onPressed:
                        _isImporting ||
                            _preview == null ||
                            _preview!.totalItems == 0
                        ? null
                        : _startImport,
                    icon: const Icon(Icons.download_done_rounded, size: 16),
                    label: const Text('Start Import'),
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
