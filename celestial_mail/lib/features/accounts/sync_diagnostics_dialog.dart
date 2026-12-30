import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/models/email_account.dart';
import '../../core/models/sync_status.dart';
import '../../core/theme/celestial_colors.dart';
import '../mail/mail_provider.dart';

class SyncDiagnosticsDialog extends ConsumerStatefulWidget {
  final List<EmailAccount> accounts;
  final String? initialAccountId;

  const SyncDiagnosticsDialog({
    super.key,
    required this.accounts,
    this.initialAccountId,
  });

  @override
  ConsumerState<SyncDiagnosticsDialog> createState() =>
      _SyncDiagnosticsDialogState();
}

class _SyncDiagnosticsDialogState extends ConsumerState<SyncDiagnosticsDialog> {
  String? _selectedAccountId;
  List<SyncDiagnosticRecord> _records = const [];
  bool _isLoading = true;
  String? _loadError;

  EmailAccount? get _selectedAccount {
    for (final account in widget.accounts) {
      if (account.id == _selectedAccountId) return account;
    }
    return null;
  }

  @override
  void initState() {
    super.initState();
    _selectedAccountId =
        widget.initialAccountId ??
        (widget.accounts.length == 1 ? widget.accounts.single.id : null);
    if (_selectedAccountId != null) {
      _loadDiagnostics();
    } else {
      _isLoading = false;
    }
  }

  Future<void> _loadDiagnostics() async {
    final accountId = _selectedAccountId;
    if (accountId == null) return;
    setState(() {
      _isLoading = true;
      _loadError = null;
    });
    try {
      final records = await ref
          .read(mailRepositoryProvider)
          .getSyncDiagnostics(accountId);
      if (!mounted || accountId != _selectedAccountId) return;
      setState(() {
        _records = records;
        _isLoading = false;
      });
    } catch (error) {
      if (!mounted || accountId != _selectedAccountId) return;
      setState(() {
        _loadError = error.toString().replaceFirst('Exception: ', '');
        _isLoading = false;
      });
    }
  }

  String _formatTimestamp(DateTime value) =>
      DateFormat('MMM d, yyyy · h:mm:ss a').format(value.toLocal());

  String _diagnosticText(SyncDiagnosticRecord record) {
    return [
      'Account: ${record.accountName}',
      'Email: ${record.accountEmail}',
      'Status: ${record.status}',
      'Started: ${_formatTimestamp(record.startedAt)}',
      'Completed: ${_formatTimestamp(record.completedAt)}',
      'Messages discovered: ${record.messagesDiscovered}',
      'Messages downloaded: ${record.messagesDownloaded}',
      'Messages skipped: ${record.messagesSkipped}',
      'Messages failed: ${record.messagesFailed}',
      if (record.failedOperation != null)
        'Failed operation: ${record.failedOperation}',
      if (record.errors.isNotEmpty) ...[
        'Errors:',
        ...record.errors.map((error) => '- $error'),
      ],
    ].join('\n');
  }

  Future<void> _copyDetails() async {
    await Clipboard.setData(
      ClipboardData(text: _records.map(_diagnosticText).join('\n\n')),
    );
    if (!mounted) return;
    ScaffoldMessenger.of(
      context,
    ).showSnackBar(const SnackBar(content: Text('Diagnostic details copied')));
  }

  Future<void> _retry() async {
    final account = _selectedAccount;
    if (account == null) return;
    await ref
        .read(mailProvider.notifier)
        .triggerSendReceive(accountId: account.id);
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Retry started for ${account.displayName}')),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: Colors.transparent,
      child: Container(
        width: 680,
        constraints: const BoxConstraints(maxHeight: 680),
        padding: const EdgeInsets.all(24),
        decoration: BoxDecoration(
          color: palette.content,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: palette.border),
          boxShadow: [
            BoxShadow(
              color: Colors.black.withValues(alpha: 0.4),
              blurRadius: 32,
              offset: const Offset(0, 16),
            ),
          ],
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(Icons.monitor_heart_outlined, color: palette.accent),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    'Synchronization diagnostics',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 18,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                ),
                IconButton(
                  tooltip: 'Close',
                  onPressed: () => Navigator.of(context).pop(),
                  icon: Icon(Icons.close, color: palette.muted),
                ),
              ],
            ),
            if (widget.accounts.length > 1)
              Padding(
                padding: const EdgeInsets.only(bottom: 12),
                child: DropdownButtonFormField<String>(
                  initialValue: _selectedAccountId,
                  decoration: const InputDecoration(labelText: 'Account'),
                  items: widget.accounts
                      .map(
                        (account) => DropdownMenuItem(
                          value: account.id,
                          child: Text(
                            '${account.displayName} · ${account.emailAddress}',
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                      )
                      .toList(),
                  onChanged: (id) {
                    if (id == null) return;
                    setState(() => _selectedAccountId = id);
                    _loadDiagnostics();
                  },
                ),
              ),
            if (_selectedAccount != null) ...[
              Text(
                '${_selectedAccount!.displayName} · ${_selectedAccount!.emailAddress}',
                style: TextStyle(color: palette.muted, fontSize: 12),
              ),
              const SizedBox(height: 12),
            ],
            Flexible(
              child: _isLoading
                  ? const Center(
                      child: Padding(
                        padding: EdgeInsets.all(32),
                        child: CircularProgressIndicator(),
                      ),
                    )
                  : _loadError != null
                  ? Center(
                      child: Text(
                        'Could not load synchronization records:\n$_loadError',
                        style: const TextStyle(color: Colors.redAccent),
                        textAlign: TextAlign.center,
                      ),
                    )
                  : _selectedAccount == null
                  ? Center(
                      child: Text(
                        'No connected accounts are available.',
                        style: TextStyle(color: palette.muted),
                      ),
                    )
                  : _records.isEmpty
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(32),
                        child: Text(
                          'No synchronization history has been recorded for this account yet.',
                          style: TextStyle(color: palette.muted),
                          textAlign: TextAlign.center,
                        ),
                      ),
                    )
                  : ListView.separated(
                      shrinkWrap: true,
                      itemCount: _records.length,
                      separatorBuilder: (_, _) => const SizedBox(height: 10),
                      itemBuilder: (context, index) {
                        final record = _records[index];
                        final hasFailure =
                            record.messagesFailed > 0 ||
                            record.errors.isNotEmpty ||
                            record.status == 'auth_required' ||
                            record.status == 'failed' ||
                            record.status == 'offline';
                        return Container(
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
                                children: [
                                  Icon(
                                    hasFailure
                                        ? Icons.error_outline
                                        : Icons.check_circle_outline,
                                    size: 17,
                                    color: hasFailure
                                        ? Colors.redAccent
                                        : Colors.green,
                                  ),
                                  const SizedBox(width: 8),
                                  Expanded(
                                    child: Text(
                                      '${record.status.replaceAll('_', ' ')} · ${_formatTimestamp(record.completedAt)}',
                                      style: TextStyle(
                                        color: palette.text,
                                        fontWeight: FontWeight.w600,
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                              const SizedBox(height: 8),
                              Text(
                                'Started ${_formatTimestamp(record.startedAt)} · Completed ${_formatTimestamp(record.completedAt)}',
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 11,
                                ),
                              ),
                              const SizedBox(height: 6),
                              Text(
                                'Discovered ${record.messagesDiscovered} · Downloaded ${record.messagesDownloaded} · Skipped ${record.messagesSkipped} · Failed ${record.messagesFailed}',
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 12,
                                ),
                              ),
                              if (record.failedOperation != null) ...[
                                const SizedBox(height: 6),
                                Text(
                                  'Failed operation: ${record.failedOperation}',
                                  style: const TextStyle(
                                    color: Colors.redAccent,
                                    fontSize: 12,
                                    fontWeight: FontWeight.w600,
                                  ),
                                ),
                              ],
                              for (final error in record.errors)
                                Padding(
                                  padding: const EdgeInsets.only(top: 5),
                                  child: SelectableText(
                                    error,
                                    style: const TextStyle(
                                      color: Colors.redAccent,
                                      fontSize: 11,
                                    ),
                                  ),
                                ),
                            ],
                          ),
                        );
                      },
                    ),
            ),
            const SizedBox(height: 14),
            Wrap(
              alignment: WrapAlignment.end,
              spacing: 4,
              runSpacing: 4,
              children: [
                TextButton.icon(
                  onPressed: _isLoading || _selectedAccount == null
                      ? null
                      : _retry,
                  icon: const Icon(Icons.refresh, size: 16),
                  label: const Text('Retry Sync'),
                ),
                TextButton.icon(
                  onPressed: _records.isEmpty || _isLoading
                      ? null
                      : _copyDetails,
                  icon: const Icon(Icons.copy, size: 16),
                  label: const Text('Copy Diagnostic Details'),
                ),
                TextButton(
                  onPressed: () => Navigator.of(context).pop(),
                  child: const Text('Close'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
