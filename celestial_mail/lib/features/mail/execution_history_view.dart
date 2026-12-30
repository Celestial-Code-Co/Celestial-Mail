import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/theme/celestial_colors.dart';
import '../../core/widgets/celestial_components.dart';
import '../navigation/navigation_provider.dart';
import 'mail_provider.dart';

/// Workspace view for Rules & Workflow Execution History and Rule Conflict Auditing.
class ExecutionHistoryView extends ConsumerStatefulWidget {
  const ExecutionHistoryView({super.key});

  @override
  ConsumerState<ExecutionHistoryView> createState() =>
      _ExecutionHistoryViewState();
}

class _ExecutionHistoryViewState extends ConsumerState<ExecutionHistoryView> {
  bool _loading = true;
  String? _error;
  String _filter = 'all'; // 'all' | 'workflows' | 'rules' | 'conflicts'
  List<Map<String, dynamic>> _workflowExecutions = const [];
  List<Map<String, dynamic>> _ruleLogs = const [];
  List<Map<String, dynamic>> _conflicts = const [];

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final repo = ref.read(mailRepositoryProvider);
      final results = await Future.wait([
        repo.getWorkflowExecutions(limit: 100),
        repo.getRuleExecutionLogs(limit: 100),
        repo.detectRuleConflicts(),
      ]);
      if (!mounted) return;
      setState(() {
        _workflowExecutions = results[0];
        _ruleLogs = results[1];
        _conflicts = results[2];
        _loading = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = e.toString();
      });
    }
  }

  String _formatTimestamp(dynamic raw) {
    if (raw is int && raw > 0) {
      final dt = DateTime.fromMillisecondsSinceEpoch(raw);
      return DateFormat('MMM d, h:mm a').format(dt);
    }
    if (raw is String && raw.trim().isNotEmpty) {
      final parsed = DateTime.tryParse(raw.trim());
      if (parsed != null) {
        return DateFormat('MMM d, h:mm a').format(parsed.toLocal());
      }
      return raw;
    }
    return '';
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final pendingApprovals = _workflowExecutions
        .where((e) => e['status']?.toString() == 'waiting_approval')
        .length;

    return Container(
      color: palette.content,
      padding: const EdgeInsets.fromLTRB(28, 20, 28, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          CelestialBreadcrumbs(
            items: [
              (
                label: 'Mail',
                onTap: () => ref
                    .read(navigationProvider.notifier)
                    .setSection(NavSection.mail),
              ),
              (
                label: 'Rules & Automation',
                onTap: () => ref
                    .read(navigationProvider.notifier)
                    .setSection(NavSection.rules),
              ),
              (label: 'Execution History', onTap: null),
            ],
          ),
          const SizedBox(height: 10),
          Row(
            children: [
              Container(
                width: 34,
                height: 34,
                decoration: BoxDecoration(
                  color: palette.accent.withValues(alpha: 0.12),
                  borderRadius: BorderRadius.circular(10),
                ),
                alignment: Alignment.center,
                child: Icon(
                  Icons.history_rounded,
                  color: palette.accent,
                  size: 18,
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Execution History',
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 20,
                        fontWeight: FontWeight.w700,
                        letterSpacing: -0.3,
                      ),
                    ),
                    Text(
                      'Audit automated rule matches, workflow pipeline runs, and pending approvals',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 12),
              OutlinedButton.icon(
                onPressed: () => ref
                    .read(navigationProvider.notifier)
                    .setSection(NavSection.rules),
                icon: const Icon(Icons.rule_folder_outlined, size: 15),
                label: const Text('Rules & Automation'),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: _loading ? null : _load,
                icon: const Icon(Icons.refresh_rounded, size: 15),
                label: const Text('Refresh'),
              ),
            ],
          ),
          const SizedBox(height: 16),

          // Filter Chips
          SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: Row(
              children: [
                _FilterChip(
                  label:
                      'All (${_workflowExecutions.length + _ruleLogs.length})',
                  selected: _filter == 'all',
                  palette: palette,
                  onTap: () => setState(() => _filter = 'all'),
                ),
                const SizedBox(width: 8),
                _FilterChip(
                  label: 'Workflows (${_workflowExecutions.length})',
                  selected: _filter == 'workflows',
                  palette: palette,
                  onTap: () => setState(() => _filter = 'workflows'),
                ),
                const SizedBox(width: 8),
                _FilterChip(
                  label: 'Rule Matches (${_ruleLogs.length})',
                  selected: _filter == 'rules',
                  palette: palette,
                  onTap: () => setState(() => _filter = 'rules'),
                ),
                const SizedBox(width: 8),
                _FilterChip(
                  label: pendingApprovals > 0
                      ? 'Conflicts (${_conflicts.length}) · $pendingApprovals approval'
                      : 'Conflicts (${_conflicts.length})',
                  selected: _filter == 'conflicts',
                  palette: palette,
                  onTap: () => setState(() => _filter = 'conflicts'),
                ),
              ],
            ),
          ),

          const SizedBox(height: 16),
          Expanded(
            child: _loading
                ? const CelestialStateView(
                    isLoading: true,
                    icon: Icons.history_rounded,
                    title: 'Loading execution history…',
                    subtitle: 'Reading workflow runs and rule audit logs.',
                  )
                : _error != null
                ? CelestialStateView(
                    icon: Icons.error_outline_rounded,
                    title: 'Could not load execution history',
                    subtitle: _error!,
                    actionLabel: 'Retry',
                    actionIcon: Icons.refresh_rounded,
                    onAction: _load,
                  )
                : _buildContent(palette),
          ),
        ],
      ),
    );
  }

  Widget _buildContent(CelestialThemePalette palette) {
    if (_filter == 'conflicts') {
      if (_conflicts.isEmpty) {
        return const CelestialStateView(
          icon: Icons.verified_outlined,
          title: 'No Rule Conflicts Detected',
          subtitle:
              'Your active mail rules have non-overlapping priorities and actions.',
        );
      }
      return ListView.separated(
        itemCount: _conflicts.length,
        separatorBuilder: (_, _) => const SizedBox(height: 8),
        itemBuilder: (_, i) {
          final c = _conflicts[i];
          return Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: palette.soft.withValues(alpha: 0.6),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: Colors.amber.withValues(alpha: 0.45)),
            ),
            child: Row(
              children: [
                const Icon(
                  Icons.warning_amber_rounded,
                  size: 18,
                  color: Colors.amber,
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    c['description']?.toString() ?? 'Rule conflict detected',
                    style: TextStyle(color: palette.text, fontSize: 13),
                  ),
                ),
              ],
            ),
          );
        },
      );
    }

    final showWorkflows = _filter == 'all' || _filter == 'workflows';
    final showRules = _filter == 'all' || _filter == 'rules';

    final items = <Widget>[];
    if (showWorkflows && _workflowExecutions.isNotEmpty) {
      items.add(
        const CelestialSectionHeader(
          label: 'WORKFLOW EXECUTIONS',
          padding: EdgeInsets.only(bottom: 8),
        ),
      );
      for (final ex in _workflowExecutions) {
        final status = ex['status']?.toString() ?? 'completed';
        final logs = (ex['logs'] as List<dynamic>? ?? const [])
            .map((e) => e.toString())
            .join(' → ');
        final ts = _formatTimestamp(ex['started_at'] ?? ex['created_at']);
        final isWaiting = status == 'waiting_approval';
        final isFailed = status == 'failed';

        items.add(
          Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: palette.soft.withValues(alpha: 0.5),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: palette.border),
            ),
            child: Row(
              children: [
                Container(
                  width: 8,
                  height: 8,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: isFailed
                        ? palette.danger
                        : (isWaiting ? Colors.amber : palette.statusOnline),
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Expanded(
                            child: Text(
                              ex['workflow_name']?.toString() ?? 'Workflow',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 13,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                          if (ts.isNotEmpty)
                            Text(
                              ts,
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 11,
                              ),
                            ),
                        ],
                      ),
                      const SizedBox(height: 3),
                      Text(
                        logs.isNotEmpty ? logs : 'Status: $status',
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 12,
                        ),
                      ),
                    ],
                  ),
                ),
                if (isWaiting) ...[
                  const SizedBox(width: 12),
                  FilledButton(
                    onPressed: () async {
                      await ref
                          .read(mailRepositoryProvider)
                          .approveWorkflowExecution(ex['id'].toString());
                      await _load();
                    },
                    style: FilledButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                    ),
                    child: const Text('Approve'),
                  ),
                ],
              ],
            ),
          ),
        );
      }
      if (showRules && _ruleLogs.isNotEmpty) {
        items.add(const SizedBox(height: 12));
      }
    }

    if (showRules && _ruleLogs.isNotEmpty) {
      items.add(
        const CelestialSectionHeader(
          label: 'RULE EXECUTION LOGS',
          padding: EdgeInsets.only(bottom: 8),
        ),
      );
      for (final log in _ruleLogs) {
        final actions = (log['actions_taken'] as List<dynamic>? ?? const [])
            .map((e) => e.toString())
            .join(', ');
        final ts = _formatTimestamp(log['executed_at'] ?? log['timestamp']);
        items.add(
          Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: palette.soft.withValues(alpha: 0.4),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: palette.border),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Icon(Icons.rule_rounded, size: 15, color: palette.accent),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        log['rule_name']?.toString() ?? 'Rule',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 13,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                    if (ts.isNotEmpty)
                      Text(
                        ts,
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                  ],
                ),
                const SizedBox(height: 4),
                Text(
                  log['explanation']?.toString() ?? '',
                  style: TextStyle(color: palette.textSecondary, fontSize: 12),
                ),
                if (actions.isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Text(
                    'Actions: $actions',
                    style: TextStyle(color: palette.muted, fontSize: 11.5),
                  ),
                ],
              ],
            ),
          ),
        );
      }
    }

    if (items.isEmpty) {
      return CelestialStateView(
        icon: Icons.history_toggle_off_rounded,
        title: 'No Execution History Yet',
        subtitle:
            'When rules or automation workflows run on incoming or selected messages, their audit trail appears here.',
        actionLabel: 'Open Rules & Automation',
        actionIcon: Icons.rule_folder_outlined,
        onAction: () =>
            ref.read(navigationProvider.notifier).setSection(NavSection.rules),
      );
    }

    return ListView(children: items);
  }
}

class _FilterChip extends StatelessWidget {
  final String label;
  final bool selected;
  final CelestialThemePalette palette;
  final VoidCallback onTap;

  const _FilterChip({
    required this.label,
    required this.selected,
    required this.palette,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
          decoration: BoxDecoration(
            color: selected
                ? palette.accent.withValues(alpha: 0.14)
                : palette.soft,
            borderRadius: BorderRadius.circular(16),
            border: Border.all(
              color: selected
                  ? palette.accent.withValues(alpha: 0.45)
                  : palette.border,
            ),
          ),
          child: Text(
            label,
            style: TextStyle(
              color: selected ? palette.accent : palette.textSecondary,
              fontSize: 12,
              fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
            ),
          ),
        ),
      ),
    );
  }
}
