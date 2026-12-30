import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import '../mail/mail_provider.dart';

/// User-configurable Automatic Email Cleanup card inside Settings → Storage & Backup.
/// Supports custom retention months (never locked to presets), per-folder policies,
/// starred/important exclusions, separate Trash/Spam retention days, preview, and safe run.
class AutomaticEmailCleanupCard extends ConsumerStatefulWidget {
  const AutomaticEmailCleanupCard({super.key});

  @override
  ConsumerState<AutomaticEmailCleanupCard> createState() =>
      _AutomaticEmailCleanupCardState();
}

class _AutomaticEmailCleanupCardState
    extends ConsumerState<AutomaticEmailCleanupCard> {
  bool _loading = true;
  bool _busy = false;
  bool _enabled = false;
  bool _excludeStarred = true;
  bool _excludeImportant = true;
  final Set<String> _folders = {'inbox', 'sent', 'archive'};
  final _monthsCtrl = TextEditingController(text: '24');
  final _trashDaysCtrl = TextEditingController(text: '30');
  final _spamDaysCtrl = TextEditingController(text: '30');
  Map<String, dynamic>? _preview;
  String? _statusMessage;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _monthsCtrl.dispose();
    _trashDaysCtrl.dispose();
    _spamDaysCtrl.dispose();
    super.dispose();
  }

  void _applyPolicy(Map<String, dynamic> p) {
    _enabled = p['enabled'] == true;
    _excludeStarred = p['exclude_starred'] != false;
    _excludeImportant = p['exclude_important'] != false;
    _monthsCtrl.text = '${(p['retention_months'] as num?)?.toInt() ?? 24}';
    _trashDaysCtrl.text =
        '${(p['trash_retention_days'] as num?)?.toInt() ?? 30}';
    _spamDaysCtrl.text = '${(p['spam_retention_days'] as num?)?.toInt() ?? 30}';
    final list = (p['folders'] as List?)?.map((e) => '$e').toList();
    if (list != null) {
      _folders
        ..clear()
        ..addAll(list);
    }
  }

  Map<String, dynamic>? _buildPolicy() {
    final months = int.tryParse(_monthsCtrl.text.trim());
    final trashDays = int.tryParse(_trashDaysCtrl.text.trim());
    final spamDays = int.tryParse(_spamDaysCtrl.text.trim());
    if (months == null || months < 1 || months > 240) {
      setState(
        () => _errorMessage =
            'Enter a custom retention period between 1 and 240 months.',
      );
      return null;
    }
    if (trashDays == null || trashDays < 0 || trashDays > 3650) {
      setState(
        () => _errorMessage = 'Trash retention must be 0–3650 days (0 = keep).',
      );
      return null;
    }
    if (spamDays == null || spamDays < 0 || spamDays > 3650) {
      setState(
        () => _errorMessage = 'Spam retention must be 0–3650 days (0 = keep).',
      );
      return null;
    }
    return {
      'enabled': _enabled,
      'retention_months': months,
      'folders': _folders.toList()..sort(),
      'exclude_starred': _excludeStarred,
      'exclude_important': _excludeImportant,
      'trash_retention_days': trashDays,
      'spam_retention_days': spamDays,
    };
  }

  Future<void> _load() async {
    try {
      final p = await ref.read(mailRepositoryProvider).getCleanupPolicy();
      if (!mounted) return;
      setState(() {
        _applyPolicy(p);
        _loading = false;
      });
    } catch (_) {
      if (mounted) setState(() => _loading = false);
    }
  }

  Future<void> _savePolicy() async {
    final policy = _buildPolicy();
    if (policy == null) return;
    setState(() {
      _busy = true;
      _errorMessage = null;
      _statusMessage = null;
    });
    try {
      final saved = await ref
          .read(mailRepositoryProvider)
          .setCleanupPolicy(policy);
      if (!mounted) return;
      setState(() {
        _applyPolicy(saved);
        _busy = false;
        _statusMessage = 'Cleanup policy saved inside CelestialMail.cst.';
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _errorMessage = '$e'.replaceFirst('Exception: ', '');
        });
      }
    }
  }

  Future<void> _runPreview() async {
    final policy = _buildPolicy();
    if (policy == null) return;
    setState(() {
      _busy = true;
      _errorMessage = null;
      _statusMessage = null;
    });
    try {
      final res = await ref
          .read(mailRepositoryProvider)
          .previewCleanupPolicy(policy);
      if (!mounted) return;
      setState(() {
        _preview = res;
        _busy = false;
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _errorMessage = '$e'.replaceFirst('Exception: ', '');
        });
      }
    }
  }

  Future<void> _runCleanup() async {
    final policy = _buildPolicy();
    if (policy == null) return;
    final preview =
        _preview ??
        await ref.read(mailRepositoryProvider).previewCleanupPolicy(policy);
    final total = (preview['total_eligible'] as num?)?.toInt() ?? 0;
    if (!mounted) return;
    if (total == 0) {
      setState(() {
        _preview = preview;
        _statusMessage = 'No messages match the current cleanup policy.';
      });
      return;
    }
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Run automatic email cleanup?'),
        content: SizedBox(
          width: 420,
          child: Text(
            'This will permanently remove $total eligible message(s) from local .cst storage:\n'
            '• Selected folders: ${preview['regular_eligible'] ?? 0}\n'
            '• Trash: ${preview['trash_eligible'] ?? 0}\n'
            '• Spam: ${preview['spam_eligible'] ?? 0}\n\n'
            'Starred/important protections are applied. Cleanup will refuse to run while synchronization is active.',
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: const Color(0xFFEF4444),
              foregroundColor: Colors.white,
            ),
            onPressed: () => Navigator.pop(ctx, true),
            child: Text('Delete $total'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() {
      _busy = true;
      _errorMessage = null;
      _statusMessage = null;
    });
    try {
      final res = await ref
          .read(mailRepositoryProvider)
          .runCleanupPolicy(policy);
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (!mounted) return;
      setState(() {
        _preview = null;
        _busy = false;
        _statusMessage =
            'Removed ${res['total_deleted'] ?? 0} message(s) (folders: ${res['regular_deleted'] ?? 0}, Trash: ${res['trash_deleted'] ?? 0}, Spam: ${res['spam_deleted'] ?? 0}).';
      });
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _errorMessage = '$e'.replaceFirst('Exception: ', '');
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: palette.border),
      ),
      child: Material(
        type: MaterialType.transparency,
        child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'MAIL RETENTION & CLEANUP',
            style: TextStyle(
              color: palette.muted,
              fontSize: 10.5,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.8,
            ),
          ),
          const SizedBox(height: 6),
          Text(
            'Automatically remove emails older than your custom retention period in months. Protected emails stay safe, and settings persist inside CelestialMail.cst.',
            style: TextStyle(color: palette.muted, fontSize: 12),
          ),
          const SizedBox(height: 12),
          if (_loading)
            const LinearProgressIndicator(minHeight: 2)
          else ...[
            SwitchListTile.adaptive(
              contentPadding: EdgeInsets.zero,
              title: Text(
                'Enable automatic retention cleanup',
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                ),
              ),
              value: _enabled,
              onChanged: (v) => setState(() => _enabled = v),
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 12,
              runSpacing: 10,
              children: [
                SizedBox(
                  width: 170,
                  child: TextField(
                    controller: _monthsCtrl,
                    keyboardType: TextInputType.number,
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                    decoration: const InputDecoration(
                      labelText: 'Retention (months)',
                      isDense: true,
                      border: OutlineInputBorder(),
                    ),
                  ),
                ),
                SizedBox(
                  width: 165,
                  child: TextField(
                    controller: _trashDaysCtrl,
                    keyboardType: TextInputType.number,
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                    decoration: const InputDecoration(
                      labelText: 'Trash days (0=keep)',
                      isDense: true,
                      border: OutlineInputBorder(),
                    ),
                  ),
                ),
                SizedBox(
                  width: 165,
                  child: TextField(
                    controller: _spamDaysCtrl,
                    keyboardType: TextInputType.number,
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                    decoration: const InputDecoration(
                      labelText: 'Spam days (0=keep)',
                      isDense: true,
                      border: OutlineInputBorder(),
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 10),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                FilterChip(
                  label: const Text('All Mail'),
                  selected:
                      _folders.contains('inbox') &&
                      _folders.contains('sent') &&
                      _folders.contains('archive'),
                  onSelected: (sel) => setState(() {
                    if (sel) {
                      _folders.addAll(const ['inbox', 'sent', 'archive']);
                    } else {
                      _folders.clear();
                    }
                  }),
                ),
                for (final (key, label) in const [
                  ('inbox', 'Inbox'),
                  ('sent', 'Sent'),
                  ('archive', 'Archive'),
                ])
                  FilterChip(
                    label: Text(label),
                    selected: _folders.contains(key),
                    onSelected: (sel) => setState(() {
                      if (sel) {
                        _folders.add(key);
                      } else {
                        _folders.remove(key);
                      }
                    }),
                  ),
                FilterChip(
                  label: const Text('Exclude starred'),
                  selected: _excludeStarred,
                  onSelected: (v) => setState(() => _excludeStarred = v),
                ),
                FilterChip(
                  label: const Text('Exclude important'),
                  selected: _excludeImportant,
                  onSelected: (v) => setState(() => _excludeImportant = v),
                ),
              ],
            ),
            const SizedBox(height: 12),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                FilledButton(
                  onPressed: _busy ? null : _savePolicy,
                  child: const Text('Save Policy'),
                ),
                OutlinedButton(
                  onPressed: _busy ? null : _runPreview,
                  child: const Text('Preview Eligible Emails'),
                ),
                OutlinedButton(
                  onPressed: _busy ? null : _runCleanup,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: const Color(0xFFEF4444),
                    side: const BorderSide(color: Color(0xFFEF4444)),
                  ),
                  child: const Text('Run Cleanup'),
                ),
              ],
            ),
            if (_preview != null) ...[
              const SizedBox(height: 10),
              Text(
                'Eligible for deletion: ${_preview!['total_eligible'] ?? 0} total '
                '(folders: ${_preview!['regular_eligible'] ?? 0}, '
                'Trash: ${_preview!['trash_eligible'] ?? 0}, '
                'Spam: ${_preview!['spam_eligible'] ?? 0})',
                style: TextStyle(
                  color: palette.textSecondary,
                  fontSize: 12,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
            if (_errorMessage != null) ...[
              const SizedBox(height: 8),
              Text(
                _errorMessage!,
                style: const TextStyle(color: Colors.redAccent, fontSize: 12),
              ),
            ],
            if (_statusMessage != null) ...[
              const SizedBox(height: 8),
              Text(
                _statusMessage!,
                style: TextStyle(color: palette.statusOnline, fontSize: 12),
              ),
            ],
          ],
        ],
      ),
      ),
    );
  }
}
