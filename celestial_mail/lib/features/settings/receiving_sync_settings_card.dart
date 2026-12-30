import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/receiving_config.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/widgets/celestial_popup.dart';
import '../mail/mail_provider.dart';

/// Real backend-connected `Settings → Mail → Receiving & Sync Performance` panel.
/// Every control maps directly to Rust `SyncPerformanceStore` and `SyncEngine`.
class ReceivingSyncSettingsCard extends ConsumerStatefulWidget {
  const ReceivingSyncSettingsCard({super.key});

  @override
  ConsumerState<ReceivingSyncSettingsCard> createState() =>
      _ReceivingSyncSettingsCardState();
}

class _ReceivingSyncSettingsCardState
    extends ConsumerState<ReceivingSyncSettingsCard> {
  static const Map<String, Map<String, dynamic>> _modePresets = {
    'economy': {
      'initial_batch_size': 150,
      'background_batch_size': 50,
      'attachment_batch_size': 10,
      'max_concurrency': 1,
      'attachment_priority': 'low',
      'adaptive_batching': false,
      'fetch_attachments_inline': false,
    },
    'balanced': {
      'initial_batch_size': 400,
      'background_batch_size': 150,
      'attachment_batch_size': 25,
      'max_concurrency': 2,
      'attachment_priority': 'normal',
      'adaptive_batching': false,
      'fetch_attachments_inline': false,
    },
    'fast': {
      'initial_batch_size': 800,
      'background_batch_size': 300,
      'attachment_batch_size': 50,
      'max_concurrency': 3,
      'attachment_priority': 'normal',
      'adaptive_batching': true,
      'fetch_attachments_inline': false,
    },
    'maximum': {
      'initial_batch_size': 1500,
      'background_batch_size': 500,
      'attachment_batch_size': 100,
      'max_concurrency': 4,
      'attachment_priority': 'high',
      'adaptive_batching': true,
      'fetch_attachments_inline': true,
    },
  };

  String _selectedAccountId = ''; // '' = Global default
  bool _hasOverride = false;
  bool _loading = true;
  bool _saving = false;
  String? _statusMessage;
  String? _errorMessage;

  String _speedMode = 'balanced';
  int _initialBatch = 400;
  int _backgroundBatch = 150;
  int _attachmentBatch = 25;
  int _maxConcurrency = 2;
  int _syncIntervalMinutes = 5;
  bool _autoRetry = true;
  int _retryDelayMs = 2000;
  bool _exponentialBackoff = true;
  bool _pauseSync = false;
  bool _backgroundSyncEnabled = true;
  String _attachmentPriority = 'normal';
  bool _fetchAttachmentsInline = false;
  bool _adaptiveBatching = false;

  final _initialCtrl = TextEditingController(text: '400');
  final _bgCtrl = TextEditingController(text: '150');
  final _attCtrl = TextEditingController(text: '25');
  final _retryCtrl = TextEditingController(text: '2000');

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _initialCtrl.dispose();
    _bgCtrl.dispose();
    _attCtrl.dispose();
    _retryCtrl.dispose();
    super.dispose();
  }

  void _applyMap(Map<String, dynamic> cfg) {
    _speedMode = (cfg['speed_mode'] as String? ?? 'balanced').toLowerCase();
    _initialBatch = ((cfg['initial_batch_size'] as num?)?.toInt() ?? 400).clamp(50, 2000);
    _backgroundBatch = ((cfg['background_batch_size'] as num?)?.toInt() ?? 150).clamp(50, 2000);
    _attachmentBatch = ((cfg['attachment_batch_size'] as num?)?.toInt() ?? 25).clamp(1, 200);
    _maxConcurrency = ((cfg['max_concurrency'] as num?)?.toInt() ?? 2).clamp(1, 6);
    _syncIntervalMinutes = (cfg['sync_interval_minutes'] as num?)?.toInt() ?? 5;
    _autoRetry = cfg['auto_retry'] as bool? ?? true;
    _retryDelayMs = ((cfg['retry_delay_ms'] as num?)?.toInt() ?? 2000).clamp(250, 60000);
    _exponentialBackoff = cfg['exponential_backoff'] as bool? ?? true;
    _pauseSync = cfg['pause_sync'] as bool? ?? false;
    _backgroundSyncEnabled = cfg['background_sync_enabled'] as bool? ?? true;
    _attachmentPriority = (cfg['attachment_priority'] as String? ?? 'normal').toLowerCase();
    _fetchAttachmentsInline = cfg['fetch_attachments_inline'] as bool? ?? false;
    _adaptiveBatching = cfg['adaptive_batching'] as bool? ?? false;

    _initialCtrl.text = '$_initialBatch';
    _bgCtrl.text = '$_backgroundBatch';
    _attCtrl.text = '$_attachmentBatch';
    _retryCtrl.text = '$_retryDelayMs';
  }

  Map<String, dynamic> _toMap() => {
    'speed_mode': _speedMode,
    'initial_batch_size': _initialBatch,
    'background_batch_size': _backgroundBatch,
    'attachment_batch_size': _attachmentBatch,
    'max_concurrency': _maxConcurrency,
    'sync_interval_minutes': _syncIntervalMinutes,
    'auto_retry': _autoRetry,
    'retry_delay_ms': _retryDelayMs,
    'exponential_backoff': _exponentialBackoff,
    'pause_sync': _pauseSync,
    'background_sync_enabled': _backgroundSyncEnabled,
    'attachment_priority': _attachmentPriority,
    'fetch_attachments_inline': _fetchAttachmentsInline,
    'adaptive_batching': _adaptiveBatching,
  };

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _errorMessage = null;
      _statusMessage = null;
    });
    try {
      final notifier = ref.read(receivingConfigProvider.notifier);
      final loaded = _selectedAccountId.isEmpty
          ? (
              config: await notifier.loadGlobal(),
              hasOverride: false,
            )
          : await notifier.loadAccount(_selectedAccountId);
      if (!mounted) return;
      setState(() {
        _hasOverride = loaded.hasOverride;
        _applyMap(loaded.config.toMap());
        _loading = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _errorMessage = 'Could not load sync settings: $e';
        _loading = false;
      });
    }
  }

  Future<void> _save({bool clearOverride = false}) async {
    setState(() {
      _saving = true;
      _errorMessage = null;
      _statusMessage = null;
    });
    try {
      final notifier = ref.read(receivingConfigProvider.notifier);
      final savedCfg = clearOverride
          ? await notifier.clearAccountOverride(_selectedAccountId)
          : (_selectedAccountId.isEmpty
                ? await notifier.saveGlobal(
                    ReceivingPerformanceConfig.fromMap(_toMap()),
                  )
                : await notifier.saveAccountOverride(
                    _selectedAccountId,
                    ReceivingPerformanceConfig.fromMap(_toMap()),
                  ));
      if (!mounted) return;
      final freqLabel = ref
          .read(receivingConfigProvider)
          .globalConfig
          .frequency
          .label;
      ref.read(mailProvider.notifier).applyMailSetting('sync_interval', freqLabel);
      setState(() {
        _hasOverride = !clearOverride && _selectedAccountId.isNotEmpty;
        _applyMap(savedCfg.toMap());
        _saving = false;
        _statusMessage = clearOverride
            ? 'Account now inherits global receiving settings.'
            : 'Saved. Changes apply immediately and on subsequent sync batches.';
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _saving = false;
        _errorMessage = 'Failed to save sync settings: $e';
      });
    }
  }

  void _selectMode(String mode) {
    setState(() {
      _speedMode = mode;
      final preset = _modePresets[mode];
      if (preset != null) {
        _initialBatch = preset['initial_batch_size'] as int;
        _backgroundBatch = preset['background_batch_size'] as int;
        _attachmentBatch = preset['attachment_batch_size'] as int;
        _maxConcurrency = preset['max_concurrency'] as int;
        _attachmentPriority = preset['attachment_priority'] as String;
        _adaptiveBatching = preset['adaptive_batching'] as bool;
        _fetchAttachmentsInline = preset['fetch_attachments_inline'] as bool;
        _initialCtrl.text = '$_initialBatch';
        _bgCtrl.text = '$_backgroundBatch';
        _attCtrl.text = '$_attachmentBatch';
      }
    });
    _save();
  }

  void _updateNumericField({
    required String raw,
    required int min,
    required int max,
    required void Function(int) apply,
  }) {
    final parsed = int.tryParse(raw.trim());
    if (parsed == null || parsed < min || parsed > max) {
      setState(() => _errorMessage = 'Enter a value between $min and $max.');
      return;
    }
    setState(() {
      _errorMessage = null;
      _speedMode = 'custom';
      apply(parsed);
    });
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final accounts = ref.watch(mailProvider).accounts;

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: palette.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  'RECEIVING & SYNC PERFORMANCE',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10.5,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 0.8,
                  ),
                ),
              ),
              if (_saving)
                const SizedBox(
                  width: 14,
                  height: 14,
                  child: CircularProgressIndicator(strokeWidth: 1.8),
                ),
            ],
          ),
          const SizedBox(height: 6),
          Text(
            'Tune speed modes, batch sizes, concurrency, retry backoff, and per-account overrides.',
            style: TextStyle(color: palette.muted, fontSize: 12),
          ),
          const SizedBox(height: 14),
          if (_loading)
            const LinearProgressIndicator(minHeight: 2)
          else ...[
            // Scope selector (Global vs Account override)
            Row(
              children: [
                Text(
                  'Applies to',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w500,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: CelestialDropdown<String>(
                    expanded: true,
                    value: accounts.any((a) => a.id == _selectedAccountId)
                        ? _selectedAccountId
                        : '',
                    options: [
                      const CelestialDropdownOption(
                        value: '',
                        label: 'Global default (all accounts)',
                        icon: Icons.public_rounded,
                      ),
                      ...accounts.map(
                        (a) => CelestialDropdownOption(
                          value: a.id,
                          label: a.emailAddress,
                          icon: Icons.mail_outline_rounded,
                        ),
                      ),
                    ],
                    onChanged: (v) {
                      _selectedAccountId = v;
                      _load();
                    },
                  ),
                ),
                if (_selectedAccountId.isNotEmpty && _hasOverride) ...[
                  const SizedBox(width: 8),
                  TextButton(
                    onPressed: _saving ? null : () => _save(clearOverride: true),
                    child: const Text('Use Global'),
                  ),
                ],
              ],
            ),
            if (_selectedAccountId.isNotEmpty) ...[
              const SizedBox(height: 6),
              Text(
                _hasOverride
                    ? 'Using custom per-account synchronization settings.'
                    : 'Inheriting global defaults. Saving a change creates an account override.',
                style: TextStyle(color: palette.muted, fontSize: 11.5),
              ),
            ],
            const Divider(height: 24),
            // 5 Receiving Speed Modes
            Text(
              'Receiving speed mode',
              style: TextStyle(
                color: palette.text,
                fontSize: 12.5,
                fontWeight: FontWeight.w600,
              ),
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final (id, label, hint) in const [
                  ('economy', 'Economy', '150 batch · 1 worker'),
                  ('balanced', 'Balanced', '400 batch · 2 workers'),
                  ('fast', 'Fast', '800 batch · 3 workers'),
                  ('maximum', 'Maximum', '1500 batch · 4 workers'),
                  ('custom', 'Custom', 'Manual tuning'),
                ])
                  ChoiceChip(
                    label: Text('$label ($hint)'),
                    selected: _speedMode == id,
                    onSelected: (_) => _selectMode(id),
                  ),
              ],
            ),
            const Divider(height: 24),
            // Primary Email Batch Size Slider (50..2000, default 400)
            _BatchControlRow(
              palette: palette,
              title: 'Initial synchronization batch size',
              subtitle:
                  'Target emails processed per batch cycle during initial sync (50–2,000)',
              value: _initialBatch,
              min: 50,
              max: 2000,
              divisions: 39,
              controller: _initialCtrl,
              onSliderChanged: (v) {
                setState(() {
                  _speedMode = 'custom';
                  _initialBatch = v.round();
                  _initialCtrl.text = '$_initialBatch';
                });
              },
              onSliderEnd: (_) => _save(),
              onSubmitted: (raw) {
                _updateNumericField(
                  raw: raw,
                  min: 50,
                  max: 2000,
                  apply: (v) => _initialBatch = v,
                );
                _save();
              },
            ),
            const SizedBox(height: 12),
            _BatchControlRow(
              palette: palette,
              title: 'Background synchronization batch size',
              subtitle: 'Messages processed per incremental sync cycle (50–2,000)',
              value: _backgroundBatch,
              min: 50,
              max: 2000,
              divisions: 39,
              controller: _bgCtrl,
              onSliderChanged: (v) {
                setState(() {
                  _speedMode = 'custom';
                  _backgroundBatch = v.round();
                  _bgCtrl.text = '$_backgroundBatch';
                });
              },
              onSliderEnd: (_) => _save(),
              onSubmitted: (raw) {
                _updateNumericField(
                  raw: raw,
                  min: 50,
                  max: 2000,
                  apply: (v) => _backgroundBatch = v,
                );
                _save();
              },
            ),
            const SizedBox(height: 12),
            _BatchControlRow(
              palette: palette,
              title: 'Attachment download batch size',
              subtitle: 'Attachments queued per download batch (1–200)',
              value: _attachmentBatch,
              min: 1,
              max: 200,
              divisions: 199,
              controller: _attCtrl,
              onSliderChanged: (v) {
                setState(() {
                  _speedMode = 'custom';
                  _attachmentBatch = v.round();
                  _attCtrl.text = '$_attachmentBatch';
                });
              },
              onSliderEnd: (_) => _save(),
              onSubmitted: (raw) {
                _updateNumericField(
                  raw: raw,
                  min: 1,
                  max: 200,
                  apply: (v) => _attachmentBatch = v,
                );
                _save();
              },
            ),
            const Divider(height: 24),
            // Bounded concurrency + Sync interval
            Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Max concurrent processing: $_maxConcurrency',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      Slider(
                        value: _maxConcurrency.toDouble(),
                        min: 1,
                        max: 6,
                        divisions: 5,
                        label: '$_maxConcurrency',
                        onChanged: (v) => setState(() {
                          _speedMode = 'custom';
                          _maxConcurrency = v.round();
                        }),
                        onChangeEnd: (_) => _save(),
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 16),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Polling interval (IDLE runs when supported)',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      const SizedBox(height: 6),
                      CelestialDropdown<int>(
                        expanded: true,
                        value: ReceivingFrequency.fromMinutes(
                          _syncIntervalMinutes,
                        ).minutes,
                        options: [
                          for (final freq in ReceivingFrequency.values)
                            CelestialDropdownOption(
                              value: freq.minutes,
                              label: freq.label,
                            ),
                        ],
                        onChanged: (v) {
                          setState(() => _syncIntervalMinutes = v);
                          _save();
                        },
                      ),
                    ],
                  ),
                ),
              ],
            ),
            const Divider(height: 24),
            // Advanced Controls
            Wrap(
              spacing: 18,
              runSpacing: 8,
              children: [
                FilterChip(
                  label: const Text('Pause sync'),
                  selected: _pauseSync,
                  onSelected: (v) {
                    setState(() => _pauseSync = v);
                    _save();
                  },
                ),
                FilterChip(
                  label: const Text('Background sync'),
                  selected: _backgroundSyncEnabled,
                  onSelected: (v) {
                    setState(() => _backgroundSyncEnabled = v);
                    _save();
                  },
                ),
                FilterChip(
                  label: const Text('Auto retry'),
                  selected: _autoRetry,
                  onSelected: (v) {
                    setState(() => _autoRetry = v);
                    _save();
                  },
                ),
                FilterChip(
                  label: const Text('Exponential backoff'),
                  selected: _exponentialBackoff,
                  onSelected: (v) {
                    setState(() => _exponentialBackoff = v);
                    _save();
                  },
                ),
                FilterChip(
                  label: const Text('Download attachments inline'),
                  selected: _fetchAttachmentsInline,
                  onSelected: (v) {
                    setState(() => _fetchAttachmentsInline = v);
                    _save();
                  },
                ),
              ],
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Attachment download priority',
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                      const SizedBox(height: 5),
                      CelestialDropdown<String>(
                        expanded: true,
                        value: _attachmentPriority,
                        options: const [
                          CelestialDropdownOption(value: 'low', label: 'Low'),
                          CelestialDropdownOption(
                            value: 'normal',
                            label: 'Normal',
                          ),
                          CelestialDropdownOption(value: 'high', label: 'High'),
                        ],
                        onChanged: (v) {
                          setState(() => _attachmentPriority = v);
                          _save();
                        },
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: TextField(
                    controller: _retryCtrl,
                    keyboardType: TextInputType.number,
                    style: TextStyle(color: palette.text, fontSize: 12.5),
                    decoration: _dec(palette).copyWith(
                      labelText: 'Retry delay (250–60,000 ms)',
                    ),
                    onSubmitted: (raw) {
                      _updateNumericField(
                        raw: raw,
                        min: 250,
                        max: 60000,
                        apply: (v) => _retryDelayMs = v,
                      );
                      _save();
                    },
                  ),
                ),
                const SizedBox(width: 12),
                OutlinedButton(
                  onPressed: _saving ? null : () => _selectMode('balanced'),
                  child: const Text('Reset Defaults'),
                ),
              ],
            ),
            if (_errorMessage != null) ...[
              const SizedBox(height: 10),
              Text(
                _errorMessage!,
                style: const TextStyle(color: Colors.redAccent, fontSize: 12),
              ),
            ],
            if (_statusMessage != null) ...[
              const SizedBox(height: 10),
              Text(
                _statusMessage!,
                style: TextStyle(color: palette.statusOnline, fontSize: 12),
              ),
            ],
          ],
        ],
      ),
    );
  }
}

class _BatchControlRow extends StatelessWidget {
  final CelestialThemePalette palette;
  final String title;
  final String subtitle;
  final int value;
  final int min;
  final int max;
  final int divisions;
  final TextEditingController controller;
  final ValueChanged<double> onSliderChanged;
  final ValueChanged<double> onSliderEnd;
  final ValueChanged<String> onSubmitted;

  const _BatchControlRow({
    required this.palette,
    required this.title,
    required this.subtitle,
    required this.value,
    required this.min,
    required this.max,
    required this.divisions,
    required this.controller,
    required this.onSliderChanged,
    required this.onSliderEnd,
    required this.onSubmitted,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 12.5,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  Text(
                    subtitle,
                    style: TextStyle(color: palette.muted, fontSize: 11.2),
                  ),
                ],
              ),
            ),
            const SizedBox(width: 10),
            SizedBox(
              width: 82,
              child: TextField(
                controller: controller,
                keyboardType: TextInputType.number,
                textAlign: TextAlign.center,
                style: TextStyle(color: palette.text, fontSize: 12.5),
                decoration: _dec(palette),
                onSubmitted: onSubmitted,
              ),
            ),
          ],
        ),
        Slider(
          value: value.clamp(min, max).toDouble(),
          min: min.toDouble(),
          max: max.toDouble(),
          divisions: divisions,
          label: '$value',
          onChanged: onSliderChanged,
          onChangeEnd: onSliderEnd,
        ),
      ],
    );
  }
}

InputDecoration _dec(CelestialThemePalette palette) => InputDecoration(
  filled: true,
  fillColor: palette.soft,
  isDense: true,
  contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 9),
  border: OutlineInputBorder(
    borderRadius: BorderRadius.circular(8),
    borderSide: BorderSide(color: palette.border),
  ),
  enabledBorder: OutlineInputBorder(
    borderRadius: BorderRadius.circular(8),
    borderSide: BorderSide(color: palette.border),
  ),
);
