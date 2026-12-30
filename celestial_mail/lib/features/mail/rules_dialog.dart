import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_folder.dart';
import '../../core/rules/mail_rule.dart';
import '../../core/theme/celestial_colors.dart';
import '../navigation/navigation_provider.dart';
import 'mail_provider.dart';
import 'workflows_dialog.dart';

/// Full-pane Workspace View for the Rule Maker when opened from the Sidebar.
class RulesWorkspaceView extends ConsumerWidget {
  const RulesWorkspaceView({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    return Container(
      color: palette.content,
      padding: const EdgeInsets.fromLTRB(28, 22, 28, 22),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Container(
                width: 34,
                height: 34,
                decoration: BoxDecoration(
                  color: palette.accent.withValues(alpha: 0.14),
                  borderRadius: BorderRadius.circular(10),
                ),
                child: Icon(
                  Icons.rule_folder_outlined,
                  color: palette.accent,
                  size: 19,
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Rules & Automation',
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 20,
                        fontWeight: FontWeight.w700,
                        letterSpacing: -0.3,
                      ),
                    ),
                    Text(
                      'Create deterministic Gmail-style rules to label, categorize, archive, forward, or organize mail',
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 12),
              OutlinedButton.icon(
                onPressed: () {
                  showDialog<void>(
                    context: context,
                    barrierColor: Colors.black.withValues(alpha: 0.6),
                    builder: (_) => const WorkflowsDialog(),
                  );
                },
                icon: const Icon(Icons.account_tree_outlined, size: 15),
                label: const Text('Workflows'),
              ),
              const SizedBox(width: 8),
              OutlinedButton.icon(
                onPressed: () => ref
                    .read(navigationProvider.notifier)
                    .setSection(NavSection.executionHistory),
                icon: const Icon(Icons.history_rounded, size: 15),
                label: const Text('View History'),
              ),
            ],
          ),
          const SizedBox(height: 18),
          const Expanded(
            child: SingleChildScrollView(
              child: RulesManagementPanel(),
            ),
          ),
        ],
      ),
    );
  }
}

class RulesDialog extends ConsumerWidget {
  final String? initialSender;
  final String? initialSubject;
  final String? initialAccountId;
  final String? initialFolderId;
  final String? initialCategory;

  const RulesDialog({
    super.key,
    this.initialSender,
    this.initialSubject,
    this.initialAccountId,
    this.initialFolderId,
    this.initialCategory,
  });

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 820,
        height: 620,
        child: Padding(
          padding: const EdgeInsets.all(22),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Container(
                    width: 30,
                    height: 30,
                    decoration: BoxDecoration(
                      color: palette.accent.withValues(alpha: 0.14),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: Icon(
                      Icons.filter_alt_outlined,
                      color: palette.accent,
                      size: 18,
                    ),
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Filters & Mail Rules',
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 17,
                            fontWeight: FontWeight.w600,
                            letterSpacing: -0.2,
                          ),
                        ),
                        Text(
                          'Automatically label, categorize, archive, forward, or organize incoming messages',
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(color: palette.muted, fontSize: 11.5),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 8),
                  IconButton(
                    icon: Icon(Icons.close_rounded, color: palette.muted),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 14),
              Expanded(
                child: SingleChildScrollView(
                  child: RulesManagementPanel(
                    initialSender: initialSender,
                    initialSubject: initialSubject,
                    initialAccountId: initialAccountId,
                    initialFolderId: initialFolderId,
                    initialCategory: initialCategory,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class RulesManagementPanel extends ConsumerStatefulWidget {
  final String? initialSender;
  final String? initialSubject;
  final String? initialAccountId;
  final String? initialFolderId;
  final String? initialCategory;

  const RulesManagementPanel({
    super.key,
    this.initialSender,
    this.initialSubject,
    this.initialAccountId,
    this.initialFolderId,
    this.initialCategory,
  });

  @override
  ConsumerState<RulesManagementPanel> createState() =>
      _RulesManagementPanelState();
}

class _RulesManagementPanelState extends ConsumerState<RulesManagementPanel> {
  bool _isRunning = false;
  String? _runStatus;
  List<String> _runErrors = const [];
  List<String> _runNotes = const [];
  String _ruleSearch = '';
  final TextEditingController _filterSearchCtrl = TextEditingController();

  @override
  void dispose() {
    _filterSearchCtrl.dispose();
    super.dispose();
  }

  Future<void> _previewRuleMatches(MailRule rule) async {
    final preview = await ref
        .read(mailRepositoryProvider)
        .testRulePreview(rule.toJson());
    if (!mounted) return;
    final palette = CelestialThemePalette.of(context);
    final matches = (preview['matches'] as List<dynamic>? ?? const [])
        .where((m) => (m as Map)['matched'] == true)
        .toList();
    await showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: palette.content,
        title: Text(
          'Rule Preview: ${preview['matched_count'] ?? 0} of ${preview['evaluated'] ?? 0} matched',
        ),
        content: SizedBox(
          width: 540,
          height: 360,
          child: matches.isEmpty
              ? const Center(child: Text('No existing messages matched this rule.'))
              : ListView.builder(
                  itemCount: matches.length,
                  itemBuilder: (_, i) {
                    final m = matches[i] as Map;
                    final traces = (m['traces'] as List<dynamic>? ?? const [])
                        .map((t) => (t as Map)['reason']?.toString() ?? '')
                        .join(' · ');
                    return ListTile(
                      title: Text(m['subject']?.toString() ?? '(No subject)'),
                      subtitle: Text('${m['sender'] ?? ''}\n$traces'),
                      isThreeLine: true,
                    );
                  },
                ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Future<void> _showConflictsAndLogs() async {
    final repo = ref.read(mailRepositoryProvider);
    final conflicts = await repo.detectRuleConflicts();
    final logs = await repo.getRuleExecutionLogs(limit: 50);
    if (!mounted) return;
    final palette = CelestialThemePalette.of(context);
    await showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: palette.content,
        title: const Text('Rule Conflict Detection & Execution Debugger'),
        content: SizedBox(
          width: 600,
          height: 400,
          child: SingleChildScrollView(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'Detected Conflicts (${conflicts.length})',
                  style: TextStyle(
                    color: conflicts.isEmpty ? palette.statusOnline : Colors.amber,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(height: 6),
                if (conflicts.isEmpty)
                  Text(
                    'No conflicting or shadowed rules detected.',
                    style: TextStyle(color: palette.muted, fontSize: 12),
                  )
                else
                  ...conflicts.map(
                    (c) => Padding(
                      padding: const EdgeInsets.only(bottom: 6),
                      child: Text(
                        '⚠ ${c['description']}',
                        style: TextStyle(color: palette.text, fontSize: 12),
                      ),
                    ),
                  ),
                const Divider(height: 24),
                Text(
                  'Recent Execution History (${logs.length})',
                  style: TextStyle(
                    color: palette.text,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(height: 6),
                ...logs.map(
                  (l) => Padding(
                    padding: const EdgeInsets.only(bottom: 6),
                    child: Text(
                      '• ${l['rule_name']}: ${l['explanation']} [${(l['actions_taken'] as List<dynamic>? ?? const []).join(', ')}]',
                      style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Future<void> _exportRules() async {
    final jsonText = await ref.read(mailRepositoryProvider).exportRulesJson();
    await Clipboard.setData(ClipboardData(text: jsonText));
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Rules JSON copied to clipboard.')),
      );
    }
  }

  Future<void> _importRulesDialog() async {
    final ctrl = TextEditingController();
    final raw = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Import Rules JSON'),
        content: SizedBox(
          width: 480,
          child: TextField(
            controller: ctrl,
            maxLines: 10,
            decoration: const InputDecoration(
              hintText: 'Paste exported rules JSON array here…',
              border: OutlineInputBorder(),
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Cancel'),
          ),
          ElevatedButton(
            onPressed: () => Navigator.pop(ctx, ctrl.text),
            child: const Text('Import'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    if (raw != null && raw.trim().isNotEmpty) {
      final count = await ref.read(mailRepositoryProvider).importRulesJson(raw);
      await ref.read(rulesProvider.notifier).load();
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Imported $count rule(s).')),
        );
      }
    }
  }

  @override
  void initState() {
    super.initState();
    if ((widget.initialSender != null && widget.initialSender!.isNotEmpty) ||
        (widget.initialSubject != null && widget.initialSubject!.isNotEmpty)) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          _openGmailFilterWizard(
            initialSender: widget.initialSender,
            initialSubject: widget.initialSubject,
            initialAccountId: widget.initialAccountId,
            initialFolderId: widget.initialFolderId,
            initialCategory: widget.initialCategory,
          );
        }
      });
    }
  }

  Future<void> _saveRuleSafely(MailRule rule, {bool applyNow = false}) async {
    setState(() => _runErrors = const []);
    try {
      await ref.read(rulesProvider.notifier).saveRule(rule);
      if (applyNow && mounted) {
        await _runRules('all');
      }
    } catch (e) {
      if (!mounted) return;
      setState(() => _runErrors = ['Rule validation failed: $e']);
    }
  }

  Future<void> _duplicateRule(MailRule rule) async {
    setState(() => _runErrors = const []);
    try {
      await ref.read(rulesProvider.notifier).duplicateRule(rule);
      if (mounted) {
        setState(() {
          _runStatus = 'Duplicated rule "${rule.name}".';
          _runNotes = const [];
        });
      }
    } catch (e) {
      if (!mounted) return;
      setState(() => _runErrors = ['Failed to duplicate rule: $e']);
    }
  }

  Future<void> _openGmailFilterWizard({
    String? initialSender,
    String? initialSubject,
    String? initialAccountId,
    String? initialFolderId,
    String? initialCategory,
  }) async {
    final result = await showDialog<_GmailFilterSaveResult>(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.45),
      builder: (_) => _GmailFilterWizardDialog(
        initialSender: initialSender,
        initialSubject: initialSubject,
        initialAccountId: initialAccountId,
        initialFolderId: initialFolderId,
        initialCategory: initialCategory,
        onSwitchToAdvanced: (draftRule) {
          Navigator.of(context).pop(
            _GmailFilterSaveResult(openAdvancedWith: draftRule),
          );
        },
        onTestFilter: (draftRule) => _previewRuleMatches(draftRule),
      ),
    );
    if (result == null || !mounted) return;
    if (result.openAdvancedWith != null) {
      await _openRuleEditor(existing: result.openAdvancedWith);
      return;
    }
    if (result.rule != null) {
      await _saveRuleSafely(result.rule!, applyNow: result.applyNow);
    }
  }

  Future<void> _openRuleEditor({
    MailRule? existing,
    String? initialSender,
  }) async {
    final result = await showDialog<_RuleEditorResult>(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.45),
      builder: (_) => _RuleEditorDialog(
        existing: existing,
        initialSender: initialSender,
        onPreview: _previewRuleMatches,
      ),
    );
    if (result != null) {
      await _saveRuleSafely(result.rule, applyNow: result.applyNow);
    }
  }

  Future<void> _runRules(String scope) async {
    final mailState = ref.read(mailProvider);
    setState(() {
      _isRunning = true;
      _runStatus = null;
      _runErrors = const [];
      _runNotes = const [];
    });
    try {
      final summary = await ref
          .read(rulesProvider.notifier)
          .applyRules(
            scope: scope,
            folderId: scope == 'folder' ? mailState.selectedFolderId : null,
            accountId: mailState.activeAccount.isValid
                ? mailState.activeAccount.id
                : null,
          );
      await ref.read(mailProvider.notifier).loadPersistedData();
      if (!mounted) return;
      setState(() {
        _isRunning = false;
        _runStatus =
            'Evaluated ${summary.evaluated} messages · ${summary.matched} matched · ${summary.actionsApplied} actions applied.';
        _runErrors = summary.errors;
        _runNotes = summary.notes;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isRunning = false;
        _runErrors = ['Rule execution failed: $e'];
      });
    }
  }

  String _formatGmailMatches(MailRule rule) {
    final joiner = rule.matchMode == 'any' ? ' OR ' : ' AND ';
    String fmtCond(RuleCondition c) {
      final token = switch (c.field) {
        RuleConditionField.senderAddress ||
        RuleConditionField.senderDomain =>
          'from',
        RuleConditionField.recipientAddress => 'to',
        RuleConditionField.ccAddress => 'cc',
        RuleConditionField.bccAddress => 'bcc',
        RuleConditionField.subjectContains => 'subject',
        RuleConditionField.subjectNotContains => '-subject',
        RuleConditionField.bodyContains ||
        RuleConditionField.exactText =>
          'has',
        RuleConditionField.hasAttachment => 'has:attachment',
        RuleConditionField.attachmentFilename ||
        RuleConditionField.attachmentType =>
          'filename',
        RuleConditionField.messageSize => 'size',
        RuleConditionField.existingLabel => 'label',
        RuleConditionField.category => 'category',
        RuleConditionField.folder => 'in',
        _ => _fieldLabel(c.field).toLowerCase(),
      };
      if (c.field == RuleConditionField.hasAttachment) {
        return c.value.toLowerCase() == 'false' ? '-has:attachment' : 'has:attachment';
      }
      final neg = c.negate ? 'NOT ' : '';
      return '$neg$token:(${c.value})';
    }

    final parts = <String>[
      if (rule.conditions.isNotEmpty)
        '${rule.matchMode == 'none' ? 'NOT (' : ''}${rule.conditions.map(fmtCond).join(joiner)}${rule.matchMode == 'none' ? ')' : ''}',
      for (final g in rule.conditionGroups)
        if (g.conditions.isNotEmpty)
          '${g.matchMode == 'none' ? 'NOT ' : ''}(${g.conditions.map(fmtCond).join(g.matchMode == 'any' ? ' OR ' : ' AND ')})',
    ];
    return parts.join(' AND ');
  }

  String _formatGmailActions(MailRule rule) {
    final parts = rule.actions.map((a) {
      if (a.type == RuleActionType.setCategory) {
        return 'Categorize as ${formatCategoryLabel(a.value)}';
      }
      if (a.value.isNotEmpty &&
          (a.type == RuleActionType.applyTag ||
              a.type == RuleActionType.removeTag ||
              a.type == RuleActionType.moveToFolder ||
              a.type == RuleActionType.copyToFolder ||
              a.type == RuleActionType.forwardTo)) {
        return '${_actionLabel(a.type)} "${a.value}"';
      }
      return _actionLabel(a.type);
    }).toList();
    if (rule.stopProcessing) parts.add('Stop subsequent rules');
    return parts.join(', ');
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final rules = ref.watch(rulesProvider);
    final q = _ruleSearch.trim().toLowerCase();
    final filteredRules = q.isEmpty
        ? rules
        : rules.where((r) {
            final matchesText = _formatGmailMatches(r).toLowerCase();
            final actionsText = _formatGmailActions(r).toLowerCase();
            return r.name.toLowerCase().contains(q) ||
                matchesText.contains(q) ||
                actionsText.contains(q);
          }).toList();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        // Top action toolbar (Gmail-style Create Filter + Run + Advanced Tools)
        Wrap(
          spacing: 8,
          runSpacing: 8,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            FilledButton.icon(
              onPressed: () => _openGmailFilterWizard(),
              icon: const Icon(Icons.add_rounded, size: 16),
              label: const Text('Create a new filter'),
              style: FilledButton.styleFrom(
                backgroundColor: palette.accent,
                foregroundColor: palette.actionText,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(18),
                ),
              ),
            ),
            OutlinedButton.icon(
              onPressed: () => _openRuleEditor(),
              icon: const Icon(Icons.tune_rounded, size: 15),
              label: const Text('Advanced Rule'),
            ),
            OutlinedButton.icon(
              onPressed: _isRunning || rules.isEmpty
                  ? null
                  : () => _runRules('folder'),
              icon: const Icon(Icons.play_arrow_rounded, size: 16),
              label: const Text('Run on Folder'),
            ),
            OutlinedButton.icon(
              onPressed: _isRunning || rules.isEmpty
                  ? null
                  : () => _runRules('all'),
              icon: const Icon(Icons.playlist_play_rounded, size: 16),
              label: const Text('Run on All Mail'),
            ),
            OutlinedButton.icon(
              onPressed: _showConflictsAndLogs,
              icon: const Icon(Icons.bug_report_outlined, size: 15),
              label: const Text('Debugger'),
            ),
            OutlinedButton.icon(
              onPressed: _exportRules,
              icon: const Icon(Icons.upload_file_outlined, size: 15),
              label: const Text('Export'),
            ),
            OutlinedButton.icon(
              onPressed: _importRulesDialog,
              icon: const Icon(Icons.download_outlined, size: 15),
              label: const Text('Import'),
            ),
          ],
        ),
        const SizedBox(height: 12),
        // Filter search + Natural language quick rule bar
        Row(
          children: [
            Expanded(
              flex: 2,
              child: TextField(
                controller: _filterSearchCtrl,
                decoration: InputDecoration(
                  prefixIcon: Icon(
                    Icons.search_rounded,
                    size: 16,
                    color: palette.muted,
                  ),
                  hintText: 'Search existing filters & rules…',
                  isDense: true,
                  contentPadding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 9,
                  ),
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
                onChanged: (v) => setState(() => _ruleSearch = v),
              ),
            ),
          ],
        ),
        if (_runStatus != null) ...[
          const SizedBox(height: 10),
          Text(
            _runStatus!,
            style: TextStyle(
              color: palette.statusOnline,
              fontSize: 12,
              fontWeight: FontWeight.w600,
            ),
          ),
        ],
        if (_runNotes.isNotEmpty) ...[
          const SizedBox(height: 6),
          ..._runNotes.map(
            (n) => Text(
              n,
              style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
            ),
          ),
        ],
        if (_runErrors.isNotEmpty) ...[
          const SizedBox(height: 6),
          ..._runErrors.map(
            (e) => Text(
              e,
              style: TextStyle(color: palette.danger, fontSize: 11.5),
            ),
          ),
        ],
        const SizedBox(height: 14),
        if (filteredRules.isEmpty)
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(20),
            decoration: BoxDecoration(
              color: palette.soft,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: palette.border),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  rules.isEmpty
                      ? 'The following filters are applied to all incoming mail:'
                      : 'No filters match "$_ruleSearch".',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 6),
                Text(
                  rules.isEmpty
                      ? 'No filters created yet. Click "Create a new filter" to automatically label, categorize, archive, star, or forward emails—just like Gmail Filters.'
                      : 'Try clearing the filter search box.',
                  style: TextStyle(color: palette.muted, fontSize: 12),
                ),
              ],
            ),
          )
        else
          Container(
            decoration: BoxDecoration(
              color: palette.content,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: palette.border),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(14, 10, 14, 8),
                  child: Text(
                    'The following filters are applied to all incoming mail (${filteredRules.length}):',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 11.5,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
                Divider(height: 1, color: palette.border),
                for (int i = 0; i < filteredRules.length; i++) ...[
                  if (i > 0) Divider(height: 1, color: palette.border),
                  _RuleRowCard(
                    rule: filteredRules[i],
                    priorityIndex: i + 1,
                    matchesSummary: _formatGmailMatches(filteredRules[i]),
                    actionsSummary: _formatGmailActions(filteredRules[i]),
                    canMoveUp: q.isEmpty && i > 0,
                    canMoveDown: q.isEmpty && i < filteredRules.length - 1,
                    palette: palette,
                    onToggle: (val) => _saveRuleSafely(
                      filteredRules[i].copyWith(enabled: val),
                    ),
                    onPreview: () => _previewRuleMatches(filteredRules[i]),
                    onDuplicate: () => _duplicateRule(filteredRules[i]),
                    onMoveUp: () =>
                        ref.read(rulesProvider.notifier).moveRule(i, i - 1),
                    onMoveDown: () =>
                        ref.read(rulesProvider.notifier).moveRule(i, i + 1),
                    onEdit: () => _openRuleEditor(existing: filteredRules[i]),
                    onDelete: () => ref
                        .read(rulesProvider.notifier)
                        .deleteRule(filteredRules[i].id),
                  ),
                ],
              ],
            ),
          ),
      ],
    );
  }
}

class _RuleRowCard extends StatelessWidget {
  final MailRule rule;
  final int priorityIndex;
  final String matchesSummary;
  final String actionsSummary;
  final bool canMoveUp;
  final bool canMoveDown;
  final CelestialThemePalette palette;
  final ValueChanged<bool> onToggle;
  final VoidCallback onPreview;
  final VoidCallback onDuplicate;
  final VoidCallback onMoveUp;
  final VoidCallback onMoveDown;
  final VoidCallback onEdit;
  final VoidCallback onDelete;

  const _RuleRowCard({
    required this.rule,
    required this.priorityIndex,
    required this.matchesSummary,
    required this.actionsSummary,
    required this.canMoveUp,
    required this.canMoveDown,
    required this.palette,
    required this.onToggle,
    required this.onPreview,
    required this.onDuplicate,
    required this.onMoveUp,
    required this.onMoveDown,
    required this.onEdit,
    required this.onDelete,
  });

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
            decoration: BoxDecoration(
              color: palette.soft,
              borderRadius: BorderRadius.circular(6),
            ),
            child: Text(
              '#$priorityIndex',
              style: TextStyle(
                color: palette.muted,
                fontSize: 10.5,
                fontWeight: FontWeight.w700,
              ),
            ),
          ),
          const SizedBox(width: 4),
          Transform.scale(
            scale: 0.85,
            child: Switch(value: rule.enabled, onChanged: onToggle),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  rule.name,
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 3),
                RichText(
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  text: TextSpan(
                    style: TextStyle(color: palette.textSecondary, fontSize: 12),
                    children: [
                      TextSpan(
                        text: 'Matches: ',
                        style: TextStyle(
                          color: palette.muted,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      TextSpan(text: matchesSummary),
                    ],
                  ),
                ),
                const SizedBox(height: 2),
                RichText(
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  text: TextSpan(
                    style: TextStyle(color: palette.textSecondary, fontSize: 12),
                    children: [
                      TextSpan(
                        text: 'Do this: ',
                        style: TextStyle(
                          color: palette.accent,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      TextSpan(text: actionsSummary),
                    ],
                  ),
                ),
              ],
            ),
          ),
          IconButton(
            tooltip: 'Test & preview matching messages',
            icon: Icon(Icons.visibility_outlined, size: 16, color: palette.muted),
            onPressed: onPreview,
          ),
          IconButton(
            tooltip: 'Duplicate rule',
            icon: Icon(Icons.copy_outlined, size: 15, color: palette.muted),
            onPressed: onDuplicate,
          ),
          IconButton(
            tooltip: 'Move up (higher priority)',
            icon: Icon(Icons.arrow_upward_rounded, size: 16, color: palette.muted),
            onPressed: canMoveUp ? onMoveUp : null,
          ),
          IconButton(
            tooltip: 'Move down (lower priority)',
            icon: Icon(Icons.arrow_downward_rounded, size: 16, color: palette.muted),
            onPressed: canMoveDown ? onMoveDown : null,
          ),
          IconButton(
            tooltip: 'Edit rule',
            icon: Icon(Icons.edit_outlined, size: 16, color: palette.accent),
            onPressed: onEdit,
          ),
          IconButton(
            tooltip: 'Delete rule',
            icon: Icon(Icons.delete_outline_rounded, size: 16, color: palette.danger),
            onPressed: onDelete,
          ),
        ],
      ),
    );
  }
}

class _GmailFilterSaveResult {
  final MailRule? rule;
  final bool applyNow;
  final MailRule? openAdvancedWith;

  const _GmailFilterSaveResult({
    this.rule,
    this.applyNow = false,
    this.openAdvancedWith,
  });
}

class _GmailFilterWizardDialog extends ConsumerStatefulWidget {
  final String? initialSender;
  final String? initialSubject;
  final String? initialAccountId;
  final String? initialFolderId;
  final String? initialCategory;
  final void Function(MailRule draftRule) onSwitchToAdvanced;
  final Future<void> Function(MailRule draftRule) onTestFilter;

  const _GmailFilterWizardDialog({
    this.initialSender,
    this.initialSubject,
    this.initialAccountId,
    this.initialFolderId,
    this.initialCategory,
    required this.onSwitchToAdvanced,
    required this.onTestFilter,
  });

  @override
  ConsumerState<_GmailFilterWizardDialog> createState() =>
      _GmailFilterWizardDialogState();
}

class _GmailFilterWizardDialogState
    extends ConsumerState<_GmailFilterWizardDialog> {
  int _step = 0; // 0 = Match Criteria, 1 = Actions
  late final TextEditingController _fromCtrl;
  late final TextEditingController _toCtrl;
  late final TextEditingController _subjectCtrl;
  late final TextEditingController _hasWordsCtrl;
  late final TextEditingController _doesntHaveCtrl;
  late final TextEditingController _sizeKbCtrl;
  late final TextEditingController _forwardCtrl;
  late final TextEditingController _autoReplyCtrl;
  String _sizeComparison = 'gt'; // 'gt' | 'lt'
  bool _hasAttachment = false;
  String? _filterAccountId;
  String? _filterFolderId;

  // Step 2 Gmail actions
  bool _actSkipInboxArchive = false;
  bool _actMarkRead = false;
  bool _actStar = false;
  bool _actApplyLabel = false;
  String? _selectedTagId;
  bool _actRemoveLabel = false;
  String? _removeTagId;
  bool _actCategorize = false;
  String _selectedCategory = 'updates';
  bool _actMoveFolder = false;
  String? _selectedFolderId;
  bool _actMarkImportant = false;
  bool _actDelete = false;
  bool _actForward = false;
  bool _actAutoReply = false;
  bool _actStopProcessing = false;
  bool _alsoApplyToExisting = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _fromCtrl = TextEditingController(text: widget.initialSender ?? '');
    _toCtrl = TextEditingController();
    _subjectCtrl = TextEditingController(text: widget.initialSubject ?? '');
    _hasWordsCtrl = TextEditingController();
    _doesntHaveCtrl = TextEditingController();
    _sizeKbCtrl = TextEditingController();
    _forwardCtrl = TextEditingController();
    _autoReplyCtrl = TextEditingController();
    _filterAccountId = widget.initialAccountId;
    _filterFolderId = widget.initialFolderId;
    if (widget.initialCategory != null && widget.initialCategory!.isNotEmpty) {
      _selectedCategory = widget.initialCategory!.toLowerCase();
    }
  }

  @override
  void dispose() {
    _fromCtrl.dispose();
    _toCtrl.dispose();
    _subjectCtrl.dispose();
    _hasWordsCtrl.dispose();
    _doesntHaveCtrl.dispose();
    _sizeKbCtrl.dispose();
    _forwardCtrl.dispose();
    _autoReplyCtrl.dispose();
    super.dispose();
  }

  List<RuleCondition> _buildConditions() {
    final conds = <RuleCondition>[];
    if (_fromCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.senderAddress,
        operator: RuleConditionOperator.contains,
        value: _fromCtrl.text.trim(),
      ));
    }
    if (_toCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.recipientAddress,
        operator: RuleConditionOperator.contains,
        value: _toCtrl.text.trim(),
      ));
    }
    if (_subjectCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.subjectContains,
        operator: RuleConditionOperator.contains,
        value: _subjectCtrl.text.trim(),
      ));
    }
    if (_hasWordsCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.bodyContains,
        operator: RuleConditionOperator.contains,
        value: _hasWordsCtrl.text.trim(),
      ));
    }
    if (_doesntHaveCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.bodyContains,
        operator: RuleConditionOperator.notContains,
        value: _doesntHaveCtrl.text.trim(),
      ));
    }
    if (_sizeKbCtrl.text.trim().isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.messageSize,
        operator: _sizeComparison == 'gt'
            ? RuleConditionOperator.gt
            : RuleConditionOperator.lt,
        value: _sizeKbCtrl.text.trim(),
      ));
    }
    if (_hasAttachment) {
      conds.add(const RuleCondition(
        field: RuleConditionField.hasAttachment,
        operator: RuleConditionOperator.equals,
        value: 'true',
      ));
    }
    if (_filterAccountId != null && _filterAccountId!.isNotEmpty) {
      conds.add(RuleCondition(
        field: RuleConditionField.receivingAccount,
        operator: RuleConditionOperator.equals,
        value: _filterAccountId!,
      ));
    }
    if (_filterFolderId != null &&
        _filterFolderId!.isNotEmpty &&
        !_filterFolderId!.startsWith('uf_')) {
      conds.add(RuleCondition(
        field: RuleConditionField.folder,
        operator: RuleConditionOperator.equals,
        value: _filterFolderId!,
      ));
    }
    return conds;
  }

  List<RuleAction> _buildActions() {
    final acts = <RuleAction>[];
    if (_actSkipInboxArchive) acts.add(const RuleAction(type: RuleActionType.archive));
    if (_actMarkRead) acts.add(const RuleAction(type: RuleActionType.markRead));
    if (_actStar) acts.add(const RuleAction(type: RuleActionType.star));
    if (_actApplyLabel && _selectedTagId != null && _selectedTagId!.isNotEmpty) {
      acts.add(RuleAction(type: RuleActionType.applyTag, value: _selectedTagId!));
    }
    if (_actRemoveLabel && _removeTagId != null && _removeTagId!.isNotEmpty) {
      acts.add(RuleAction(type: RuleActionType.removeTag, value: _removeTagId!));
    }
    if (_actCategorize) {
      acts.add(RuleAction(type: RuleActionType.setCategory, value: _selectedCategory));
    }
    if (_actMoveFolder && _selectedFolderId != null && _selectedFolderId!.isNotEmpty) {
      acts.add(RuleAction(type: RuleActionType.moveToFolder, value: _selectedFolderId!));
    }
    if (_actMarkImportant) {
      acts.add(const RuleAction(type: RuleActionType.markImportant));
    }
    if (_actForward && _forwardCtrl.text.trim().isNotEmpty) {
      acts.add(RuleAction(type: RuleActionType.forwardTo, value: _forwardCtrl.text.trim()));
    }
    if (_actAutoReply && _autoReplyCtrl.text.trim().isNotEmpty) {
      acts.add(RuleAction(type: RuleActionType.autoReply, value: _autoReplyCtrl.text.trim()));
    }
    if (_actDelete) acts.add(const RuleAction(type: RuleActionType.deleteMessage));
    if (_actStopProcessing) {
      acts.add(const RuleAction(type: RuleActionType.stopProcessing));
    }
    return acts;
  }

  MailRule _buildRuleDraft() {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final from = _fromCtrl.text.trim();
    final subj = _subjectCtrl.text.trim();
    final title = from.isNotEmpty
        ? 'Filter: $from'
        : (subj.isNotEmpty ? 'Filter: $subj' : 'Mail Filter $now');
    final conds = _buildConditions();
    final acts = _buildActions();
    return MailRule(
      id: 'rule_$now',
      name: title,
      enabled: true,
      priority: 0,
      matchAll: true,
      conditions: conds.isNotEmpty
          ? conds
          : const [RuleCondition(field: RuleConditionField.senderAddress, value: '')],
      actions: acts.isNotEmpty
          ? acts
          : const [RuleAction(type: RuleActionType.markRead)],
      stopProcessing: _actStopProcessing,
      createdAt: now,
      updatedAt: now,
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final tags = mailState.tags;
    final folders = <EmailFolder>[
      for (final acc in mailState.accounts) ...acc.folders,
    ];
    final categories = mailState.availableCategories;
    _selectedTagId ??= tags.isNotEmpty ? tags.first.id : null;
    _removeTagId ??= tags.isNotEmpty ? tags.first.id : null;
    _selectedFolderId ??= folders.isNotEmpty ? folders.first.id : null;
    if (!categories.contains(_selectedCategory)) {
      _selectedCategory = categories.first;
    }

    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 580,
        child: Padding(
          padding: const EdgeInsets.all(22),
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Icon(Icons.filter_alt_rounded, color: palette.accent, size: 19),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        _step == 0
                            ? 'Create Filter · Step 1 of 2 (Match Criteria)'
                            : 'Create Filter · Step 2 of 2 (When a message arrives)',
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 15.5,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                    IconButton(
                      icon: Icon(Icons.close_rounded, size: 18, color: palette.muted),
                      onPressed: () => Navigator.of(context).pop(),
                    ),
                  ],
                ),
                const SizedBox(height: 14),
                if (_step == 0) ...[
                  _gmailFieldRow(palette, 'From', _fromCtrl, 'sender@domain.com or @domain.com'),
                  _gmailFieldRow(palette, 'To', _toCtrl, 'recipient@domain.com'),
                  _gmailFieldRow(palette, 'Subject', _subjectCtrl, 'Words in subject line'),
                  _gmailFieldRow(palette, 'Has the words', _hasWordsCtrl, 'Keywords in message body'),
                  _gmailFieldRow(palette, 'Doesn’t have', _doesntHaveCtrl, 'Excluded words'),
                  Padding(
                    padding: const EdgeInsets.only(bottom: 10),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 110,
                          child: Text(
                            'Size (KB)',
                            style: TextStyle(color: palette.textSecondary, fontSize: 12.5),
                          ),
                        ),
                        SizedBox(
                          width: 155,
                          child: DropdownButtonFormField<String>(
                            initialValue: _sizeComparison,
                            isDense: true,
                            isExpanded: true,
                            decoration: const InputDecoration(
                              isDense: true,
                              contentPadding: EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 8,
                              ),
                              border: OutlineInputBorder(),
                            ),
                            items: const [
                              DropdownMenuItem(value: 'gt', child: Text('Greater than')),
                              DropdownMenuItem(value: 'lt', child: Text('Less than')),
                            ],
                            onChanged: (v) {
                              if (v != null) setState(() => _sizeComparison = v);
                            },
                          ),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: TextField(
                            controller: _sizeKbCtrl,
                            keyboardType: TextInputType.number,
                            decoration: const InputDecoration(
                              hintText: 'e.g. 500 (optional)',
                              isDense: true,
                              border: OutlineInputBorder(),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                  CheckboxListTile(
                    value: _hasAttachment,
                    onChanged: (v) => setState(() => _hasAttachment = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text(
                      'Has attachment',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                ] else ...[
                  CheckboxListTile(
                    value: _actSkipInboxArchive,
                    onChanged: (v) => setState(() => _actSkipInboxArchive = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Skip the Inbox (Archive it)', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  CheckboxListTile(
                    value: _actMarkRead,
                    onChanged: (v) => setState(() => _actMarkRead = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Mark as read', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  CheckboxListTile(
                    value: _actStar,
                    onChanged: (v) => setState(() => _actStar = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Star it', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  Row(
                    children: [
                      Checkbox(
                        value: _actApplyLabel,
                        onChanged: tags.isEmpty
                            ? null
                            : (v) => setState(() => _actApplyLabel = v ?? false),
                      ),
                      Text('Apply the label:', style: TextStyle(color: palette.text, fontSize: 13)),
                      const SizedBox(width: 10),
                      Expanded(
                        child: DropdownButtonFormField<String>(
                          initialValue: tags.any((t) => t.id == _selectedTagId) ? _selectedTagId : null,
                          isDense: true,
                          isExpanded: true,
                          decoration: const InputDecoration(
                            isDense: true,
                            contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                            border: OutlineInputBorder(),
                          ),
                          items: [
                            for (final t in tags)
                              DropdownMenuItem(value: t.id, child: Text(t.name)),
                          ],
                          onChanged: _actApplyLabel
                              ? (v) => setState(() => _selectedTagId = v)
                              : null,
                        ),
                      ),
                    ],
                  ),
                  if (tags.isNotEmpty) ...[
                    const SizedBox(height: 6),
                    Row(
                      children: [
                        Checkbox(
                          value: _actRemoveLabel,
                          onChanged: (v) => setState(() => _actRemoveLabel = v ?? false),
                        ),
                        Text('Remove label:', style: TextStyle(color: palette.text, fontSize: 13)),
                        const SizedBox(width: 10),
                        Expanded(
                          child: DropdownButtonFormField<String>(
                            initialValue: tags.any((t) => t.id == _removeTagId) ? _removeTagId : null,
                            isDense: true,
                            isExpanded: true,
                            decoration: const InputDecoration(
                              isDense: true,
                              contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                              border: OutlineInputBorder(),
                            ),
                            items: [
                              for (final t in tags)
                                DropdownMenuItem(value: t.id, child: Text(t.name)),
                            ],
                            onChanged: _actRemoveLabel
                                ? (v) => setState(() => _removeTagId = v)
                                : null,
                          ),
                        ),
                      ],
                    ),
                  ],
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      Checkbox(
                        value: _actCategorize,
                        onChanged: (v) => setState(() => _actCategorize = v ?? false),
                      ),
                      Text('Categorize as:', style: TextStyle(color: palette.text, fontSize: 13)),
                      const SizedBox(width: 10),
                      Expanded(
                        child: DropdownButtonFormField<String>(
                          initialValue: _selectedCategory,
                          isDense: true,
                          isExpanded: true,
                          decoration: const InputDecoration(
                            isDense: true,
                            contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                            border: OutlineInputBorder(),
                          ),
                          items: [
                            for (final cat in categories)
                              DropdownMenuItem(
                                value: cat,
                                child: Text(formatCategoryLabel(cat)),
                              ),
                          ],
                          onChanged: _actCategorize
                              ? (v) {
                                  if (v != null) setState(() => _selectedCategory = v);
                                }
                              : null,
                        ),
                      ),
                      const SizedBox(width: 6),
                      TextButton(
                        onPressed: () async {
                          final custom = await _promptNewCustomCategory(context);
                          if (custom != null && custom.isNotEmpty) {
                            await ref.read(mailProvider.notifier).addCustomCategory(custom);
                            if (mounted) {
                              setState(() {
                                _actCategorize = true;
                                _selectedCategory = custom;
                              });
                            }
                          }
                        },
                        child: const Text('+ Custom'),
                      ),
                    ],
                  ),
                  if (folders.isNotEmpty) ...[
                    const SizedBox(height: 6),
                    Row(
                      children: [
                        Checkbox(
                          value: _actMoveFolder,
                          onChanged: (v) => setState(() => _actMoveFolder = v ?? false),
                        ),
                        Text('Move to folder:', style: TextStyle(color: palette.text, fontSize: 13)),
                        const SizedBox(width: 10),
                        Expanded(
                          child: DropdownButtonFormField<String>(
                            initialValue: folders.any((f) => f.id == _selectedFolderId)
                                ? _selectedFolderId
                                : null,
                            isDense: true,
                            isExpanded: true,
                            decoration: const InputDecoration(
                              isDense: true,
                              contentPadding: EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                              border: OutlineInputBorder(),
                            ),
                            items: [
                              for (final f in folders)
                                DropdownMenuItem(value: f.id, child: Text(f.name)),
                            ],
                            onChanged: _actMoveFolder
                                ? (v) => setState(() => _selectedFolderId = v)
                                : null,
                          ),
                        ),
                      ],
                    ),
                  ],
                  CheckboxListTile(
                    value: _actMarkImportant,
                    onChanged: (v) => setState(() => _actMarkImportant = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Always mark as important', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  Row(
                    children: [
                      Checkbox(
                        value: _actForward,
                        onChanged: (v) => setState(() => _actForward = v ?? false),
                      ),
                      Text('Forward it to:', style: TextStyle(color: palette.text, fontSize: 13)),
                      const SizedBox(width: 10),
                      Expanded(
                        child: TextField(
                          controller: _forwardCtrl,
                          enabled: _actForward,
                          decoration: const InputDecoration(
                            hintText: 'destination@example.com',
                            isDense: true,
                            border: OutlineInputBorder(),
                          ),
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      Checkbox(
                        value: _actAutoReply,
                        onChanged: (v) => setState(() => _actAutoReply = v ?? false),
                      ),
                      Text('Auto-reply:', style: TextStyle(color: palette.text, fontSize: 13)),
                      const SizedBox(width: 10),
                      Expanded(
                        child: TextField(
                          controller: _autoReplyCtrl,
                          enabled: _actAutoReply,
                          decoration: const InputDecoration(
                            hintText: 'Reply message text…',
                            isDense: true,
                            border: OutlineInputBorder(),
                          ),
                        ),
                      ),
                    ],
                  ),
                  CheckboxListTile(
                    value: _actDelete,
                    onChanged: (v) => setState(() => _actDelete = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Delete it', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  CheckboxListTile(
                    value: _actStopProcessing,
                    onChanged: (v) => setState(() => _actStopProcessing = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text('Stop processing subsequent filters', style: TextStyle(color: palette.text, fontSize: 13)),
                  ),
                  Divider(height: 16, color: palette.border),
                  CheckboxListTile(
                    value: _alsoApplyToExisting,
                    onChanged: (v) => setState(() => _alsoApplyToExisting = v ?? false),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text(
                      'Also apply filter to matching existing messages',
                      style: TextStyle(
                        color: palette.accent,
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ],
                if (_error != null) ...[
                  const SizedBox(height: 8),
                  Text(_error!, style: TextStyle(color: palette.danger, fontSize: 12)),
                ],
                const SizedBox(height: 16),
                SizedBox(
                  width: double.infinity,
                  child: Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    alignment: WrapAlignment.spaceBetween,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      if (_step == 0)
                        TextButton(
                          onPressed: () => widget.onSwitchToAdvanced(_buildRuleDraft()),
                          child: const Text('Advanced rule builder…'),
                        )
                      else
                        TextButton(
                          onPressed: () => setState(() {
                            _error = null;
                            _step = 0;
                          }),
                          child: const Text('← Back to criteria'),
                        ),
                      Wrap(
                        spacing: 8,
                        runSpacing: 8,
                        crossAxisAlignment: WrapCrossAlignment.center,
                        children: [
                          if (_step == 0) ...[
                            OutlinedButton(
                              onPressed: () {
                                final conds = _buildConditions();
                                if (conds.isEmpty) {
                                  setState(() => _error = 'Enter at least one match condition to test.');
                                  return;
                                }
                                widget.onTestFilter(_buildRuleDraft());
                              },
                              child: const Text('Test filter'),
                            ),
                            FilledButton(
                              onPressed: () {
                                if (_sizeKbCtrl.text.trim().isNotEmpty &&
                                    int.tryParse(_sizeKbCtrl.text.trim()) ==
                                        null) {
                                  setState(
                                    () => _error =
                                        'Size threshold must be a whole number (KB).',
                                  );
                                  return;
                                }
                                if (_buildConditions().isEmpty) {
                                  setState(() => _error = 'Enter at least one match condition.');
                                  return;
                                }
                                setState(() {
                                  _error = null;
                                  _step = 1;
                                });
                              },
                              style: FilledButton.styleFrom(
                                backgroundColor: palette.accent,
                                foregroundColor: palette.actionText,
                              ),
                              child: const Text('Continue to actions →'),
                            ),
                          ] else ...[
                            TextButton(
                              onPressed: () => Navigator.of(context).pop(),
                              child: const Text('Cancel'),
                            ),
                            FilledButton(
                              onPressed: () {
                                if (_actForward) {
                                  final fwd = _forwardCtrl.text.trim();
                                  if (!fwd.contains('@') ||
                                      !fwd.split('@').last.contains('.')) {
                                    setState(
                                      () => _error =
                                          'Enter a valid email address for forwarding.',
                                    );
                                    return;
                                  }
                                }
                                if (_buildActions().isEmpty) {
                                  setState(() => _error = 'Select at least one action.');
                                  return;
                                }
                                Navigator.of(context).pop(
                                  _GmailFilterSaveResult(
                                    rule: _buildRuleDraft(),
                                    applyNow: _alsoApplyToExisting,
                                  ),
                                );
                              },
                              style: FilledButton.styleFrom(
                                backgroundColor: palette.accent,
                                foregroundColor: palette.actionText,
                              ),
                              child: const Text('Create filter'),
                            ),
                          ],
                        ],
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _gmailFieldRow(
    CelestialThemePalette palette,
    String label,
    TextEditingController ctrl,
    String hint,
  ) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: Row(
        children: [
          SizedBox(
            width: 110,
            child: Text(
              label,
              style: TextStyle(color: palette.textSecondary, fontSize: 12.5),
            ),
          ),
          Expanded(
            child: TextField(
              controller: ctrl,
              decoration: InputDecoration(
                hintText: hint,
                isDense: true,
                border: const OutlineInputBorder(),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _RuleEditorResult {
  final MailRule rule;
  final bool applyNow;

  const _RuleEditorResult({required this.rule, this.applyNow = false});
}

Future<String?> _promptNewCustomCategory(BuildContext context) async {
  final ctrl = TextEditingController();
  final palette = CelestialThemePalette.of(context);
  final res = await showDialog<String>(
    context: context,
    builder: (ctx) => AlertDialog(
      backgroundColor: palette.content,
      title: const Text('New Custom Category'),
      content: TextField(
        controller: ctrl,
        autofocus: true,
        decoration: const InputDecoration(
          labelText: 'Category name',
          hintText: 'e.g. Newsletters, Clients, Bills',
          border: OutlineInputBorder(),
          isDense: true,
        ),
        onSubmitted: (v) => Navigator.pop(ctx, v.trim().toLowerCase()),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(ctx),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop(ctx, ctrl.text.trim().toLowerCase()),
          child: const Text('Create'),
        ),
      ],
    ),
  );
  ctrl.dispose();
  if (res == null || res.trim().isEmpty) return null;
  return res.trim().toLowerCase();
}

class _RuleEditorDialog extends ConsumerStatefulWidget {
  final MailRule? existing;
  final String? initialSender;
  final Future<void> Function(MailRule draftRule)? onPreview;

  const _RuleEditorDialog({
    this.existing,
    this.initialSender,
    this.onPreview,
  });

  @override
  ConsumerState<_RuleEditorDialog> createState() => _RuleEditorDialogState();
}

class _RuleEditorDialogState extends ConsumerState<_RuleEditorDialog> {
  late final TextEditingController _nameCtrl;
  late final TextEditingController _priorityCtrl;
  late String _matchMode; // 'all' | 'any' | 'none'
  late bool _stopProcessing;
  bool _alsoApplyToExisting = false;
  late List<RuleCondition> _conditions;
  late List<RuleConditionGroup> _groups;
  late List<RuleAction> _actions;
  String? _error;

  @override
  void initState() {
    super.initState();
    final e = widget.existing;
    _nameCtrl = TextEditingController(
      text: e?.name ??
          (widget.initialSender != null
              ? 'From ${widget.initialSender}'
              : 'New Mail Rule'),
    );
    _priorityCtrl = TextEditingController(text: '${e?.priority ?? 0}');
    _matchMode = e?.matchMode ?? 'all';
    _stopProcessing = e?.stopProcessing ?? false;
    _conditions = e != null
        ? List<RuleCondition>.from(e.conditions)
        : [
            RuleCondition(
              field: RuleConditionField.senderAddress,
              value: widget.initialSender ?? '',
            ),
          ];
    _groups = e != null
        ? e.conditionGroups
            .map(
              (g) => g.copyWith(
                conditions: List<RuleCondition>.from(g.conditions),
              ),
            )
            .toList()
        : <RuleConditionGroup>[];
    _actions = e != null
        ? List<RuleAction>.from(e.actions)
        : [const RuleAction(type: RuleActionType.markRead)];
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _priorityCtrl.dispose();
    super.dispose();
  }

  MailRule? _validateAndBuild({bool requireName = true}) {
    final name = _nameCtrl.text.trim();
    if (requireName && name.isEmpty) {
      setState(() => _error = 'Rule name is required.');
      return null;
    }
    final totalConds =
        _conditions.length +
        _groups.fold<int>(0, (sum, g) => sum + g.conditions.length);
    if (totalConds == 0) {
      setState(() => _error = 'Add at least one condition.');
      return null;
    }
    final allConds = [
      ..._conditions,
      for (final g in _groups) ...g.conditions,
    ];
    for (final c in allConds) {
      final v = c.value.trim();
      if (c.field != RuleConditionField.hasAttachment &&
          c.field != RuleConditionField.mailingList &&
          v.isEmpty) {
        setState(
          () => _error =
              'Condition "${_fieldLabel(c.field)}" requires a non-empty value.',
        );
        return null;
      }
      if (c.field == RuleConditionField.messageSize &&
          int.tryParse(v) == null) {
        setState(
          () => _error = 'Message size threshold "$v" must be a whole number (KB).',
        );
        return null;
      }
    }
    if (_actions.isEmpty) {
      setState(() => _error = 'Add at least one action.');
      return null;
    }
    for (final a in _actions) {
      if (a.type == RuleActionType.forwardTo) {
        final target = a.value.trim();
        if (!target.contains('@') ||
            !target.split('@').last.contains('.')) {
          setState(
            () => _error =
                'Forward recipient "$target" must be a valid email address.',
          );
          return null;
        }
      } else if ((a.type == RuleActionType.moveToFolder ||
              a.type == RuleActionType.copyToFolder ||
              a.type == RuleActionType.applyTag ||
              a.type == RuleActionType.removeTag ||
              a.type == RuleActionType.setCategory) &&
          a.value.trim().isEmpty) {
        setState(
          () => _error =
              'Action "${_actionLabel(a.type)}" requires a target selection.',
        );
        return null;
      }
    }
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final id = widget.existing?.id ?? 'rule_$now';
    final priority = int.tryParse(_priorityCtrl.text.trim()) ?? 0;
    setState(() => _error = null);
    return MailRule(
      id: id,
      name: name.isEmpty ? 'Preview Rule' : name,
      enabled: widget.existing?.enabled ?? true,
      priority: priority,
      matchAll: _matchMode != 'any',
      matchMode: _matchMode,
      conditions: _conditions,
      conditionGroups: _groups.where((g) => g.conditions.isNotEmpty).toList(),
      actions: _actions,
      stopProcessing: _stopProcessing,
      createdAt: widget.existing?.createdAt ?? now,
      updatedAt: now,
    );
  }

  void _save() {
    final built = _validateAndBuild(requireName: true);
    if (built == null) return;
    Navigator.of(context).pop(
      _RuleEditorResult(rule: built, applyNow: _alsoApplyToExisting),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final allFolders = <EmailFolder>[
      for (final acc in mailState.accounts) ...acc.folders,
    ];
    final categories = mailState.availableCategories;

    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 780,
        height: 680,
        child: Padding(
          padding: const EdgeInsets.all(20),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                widget.existing != null ? 'Edit Mail Rule' : 'Create Mail Rule',
                style: TextStyle(
                  color: palette.text,
                  fontSize: 17,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    flex: 4,
                    child: TextField(
                      controller: _nameCtrl,
                      decoration: const InputDecoration(
                        labelText: 'Rule Name',
                        border: OutlineInputBorder(),
                        isDense: true,
                      ),
                    ),
                  ),
                  const SizedBox(width: 10),
                  SizedBox(
                    width: 110,
                    child: TextField(
                      controller: _priorityCtrl,
                      keyboardType: TextInputType.number,
                      decoration: const InputDecoration(
                        labelText: 'Priority',
                        hintText: '0 = first',
                        border: OutlineInputBorder(),
                        isDense: true,
                      ),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              Expanded(
                child: SingleChildScrollView(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Text(
                            'CONDITIONS',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                              fontWeight: FontWeight.w700,
                            ),
                          ),
                          const Spacer(),
                          SegmentedButton<String>(
                            segments: const [
                              ButtonSegment(value: 'all', label: Text('ALL (AND)')),
                              ButtonSegment(value: 'any', label: Text('ANY (OR)')),
                              ButtonSegment(value: 'none', label: Text('NONE (NOT)')),
                            ],
                            selected: {_matchMode},
                            onSelectionChanged: (s) =>
                                setState(() => _matchMode = s.first),
                          ),
                        ],
                      ),
                      const SizedBox(height: 8),
                      for (int i = 0; i < _conditions.length; i++)
                        _ConditionEditorRow(
                          condition: _conditions[i],
                          accounts: mailState.accounts,
                          folders: allFolders,
                          tags: mailState.tags,
                          categories: categories,
                          onChanged: (c) => setState(() => _conditions[i] = c),
                          onRemove: (_conditions.length + _groups.length) > 1
                              ? () => setState(() => _conditions.removeAt(i))
                              : null,
                        ),
                      Wrap(
                        spacing: 8,
                        children: [
                          TextButton.icon(
                            onPressed: () => setState(
                              () => _conditions.add(
                                const RuleCondition(
                                  field: RuleConditionField.subjectContains,
                                ),
                              ),
                            ),
                            icon: const Icon(Icons.add_rounded, size: 16),
                            label: const Text('Add Condition'),
                          ),
                          TextButton.icon(
                            onPressed: () => setState(
                              () => _groups.add(
                                const RuleConditionGroup(
                                  matchMode: 'any',
                                  conditions: [
                                    RuleCondition(
                                      field: RuleConditionField.subjectContains,
                                    ),
                                  ],
                                ),
                              ),
                            ),
                            icon: const Icon(Icons.account_tree_outlined, size: 15),
                            label: const Text('Add OR / AND / NOT Group'),
                          ),
                        ],
                      ),
                      for (int gIdx = 0; gIdx < _groups.length; gIdx++) ...[
                        const SizedBox(height: 8),
                        Container(
                          padding: const EdgeInsets.all(10),
                          decoration: BoxDecoration(
                            color: palette.soft.withValues(alpha: 0.55),
                            borderRadius: BorderRadius.circular(10),
                            border: Border.all(color: palette.border),
                          ),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Row(
                                children: [
                                  Text(
                                    'CONDITION GROUP ${gIdx + 1}',
                                    style: TextStyle(
                                      color: palette.accent,
                                      fontSize: 10.5,
                                      fontWeight: FontWeight.w700,
                                    ),
                                  ),
                                  const SizedBox(width: 10),
                                  SegmentedButton<String>(
                                    segments: const [
                                      ButtonSegment(value: 'all', label: Text('AND')),
                                      ButtonSegment(value: 'any', label: Text('OR')),
                                      ButtonSegment(value: 'none', label: Text('NOT')),
                                    ],
                                    selected: {_groups[gIdx].matchMode},
                                    onSelectionChanged: (s) => setState(() {
                                      _groups[gIdx] = _groups[gIdx].copyWith(
                                        matchMode: s.first,
                                      );
                                    }),
                                  ),
                                  const Spacer(),
                                  IconButton(
                                    tooltip: 'Remove group',
                                    icon: Icon(
                                      Icons.delete_outline_rounded,
                                      size: 16,
                                      color: palette.danger,
                                    ),
                                    onPressed: () =>
                                        setState(() => _groups.removeAt(gIdx)),
                                  ),
                                ],
                              ),
                              const SizedBox(height: 8),
                              for (
                                int cIdx = 0;
                                cIdx < _groups[gIdx].conditions.length;
                                cIdx++
                              )
                                _ConditionEditorRow(
                                  condition: _groups[gIdx].conditions[cIdx],
                                  accounts: mailState.accounts,
                                  folders: allFolders,
                                  tags: mailState.tags,
                                  categories: categories,
                                  onChanged: (c) => setState(() {
                                    final nextConds = List<RuleCondition>.from(
                                      _groups[gIdx].conditions,
                                    );
                                    nextConds[cIdx] = c;
                                    _groups[gIdx] = _groups[gIdx].copyWith(
                                      conditions: nextConds,
                                    );
                                  }),
                                  onRemove: _groups[gIdx].conditions.length > 1
                                      ? () => setState(() {
                                          final nextConds =
                                              List<RuleCondition>.from(
                                                _groups[gIdx].conditions,
                                              )..removeAt(cIdx);
                                          _groups[gIdx] = _groups[gIdx]
                                              .copyWith(conditions: nextConds);
                                        })
                                      : null,
                                ),
                              TextButton.icon(
                                onPressed: () => setState(() {
                                  final nextConds = List<RuleCondition>.from(
                                    _groups[gIdx].conditions,
                                  )..add(
                                      const RuleCondition(
                                        field: RuleConditionField.bodyContains,
                                      ),
                                    );
                                  _groups[gIdx] = _groups[gIdx].copyWith(
                                    conditions: nextConds,
                                  );
                                }),
                                icon: const Icon(Icons.add_rounded, size: 15),
                                label: const Text('Add Group Condition'),
                              ),
                            ],
                          ),
                        ),
                      ],
                      const Divider(height: 24),
                      Text(
                        'ACTIONS',
                        style: TextStyle(
                          color: palette.muted,
                          fontSize: 11,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                      const SizedBox(height: 8),
                      for (int i = 0; i < _actions.length; i++)
                        _ActionEditorRow(
                          action: _actions[i],
                          folders: allFolders,
                          tags: mailState.tags,
                          categories: categories,
                          onAddCustomCategory: () async {
                            final created = await _promptNewCustomCategory(
                              context,
                            );
                            if (created != null && created.isNotEmpty) {
                              await ref
                                  .read(mailProvider.notifier)
                                  .addCustomCategory(created);
                              if (mounted) {
                                setState(() {
                                  _actions[i] = RuleAction(
                                    type: RuleActionType.setCategory,
                                    value: created,
                                  );
                                });
                              }
                            }
                          },
                          onChanged: (a) => setState(() => _actions[i] = a),
                          onRemove: _actions.length > 1
                              ? () => setState(() => _actions.removeAt(i))
                              : null,
                        ),
                      TextButton.icon(
                        onPressed: () => setState(
                          () => _actions.add(
                            const RuleAction(type: RuleActionType.markRead),
                          ),
                        ),
                        icon: const Icon(Icons.add_rounded, size: 16),
                        label: const Text('Add Action'),
                      ),
                      CheckboxListTile(
                        value: _stopProcessing,
                        onChanged: (v) =>
                            setState(() => _stopProcessing = v ?? false),
                        title: const Text(
                          'Stop processing subsequent rules after this rule matches',
                          style: TextStyle(fontSize: 12.5),
                        ),
                        contentPadding: EdgeInsets.zero,
                        controlAffinity: ListTileControlAffinity.leading,
                      ),
                      CheckboxListTile(
                        value: _alsoApplyToExisting,
                        onChanged: (v) =>
                            setState(() => _alsoApplyToExisting = v ?? false),
                        title: Text(
                          'Also apply this rule to matching existing messages on save',
                          style: TextStyle(
                            fontSize: 12.5,
                            color: palette.accent,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        contentPadding: EdgeInsets.zero,
                        controlAffinity: ListTileControlAffinity.leading,
                      ),
                    ],
                  ),
                ),
              ),
              if (_error != null) ...[
                Text(
                  _error!,
                  style: TextStyle(color: palette.danger, fontSize: 12),
                ),
                const SizedBox(height: 8),
              ],
              Row(
                mainAxisAlignment: MainAxisAlignment.end,
                children: [
                  if (widget.onPreview != null)
                    OutlinedButton.icon(
                      onPressed: () {
                        final draft = _validateAndBuild(requireName: false);
                        if (draft != null) {
                          widget.onPreview!(draft);
                        }
                      },
                      icon: const Icon(Icons.visibility_outlined, size: 15),
                      label: const Text('Preview Matches'),
                    ),
                  const Spacer(),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: const Text('Cancel'),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton(
                    onPressed: _save,
                    style: ElevatedButton.styleFrom(
                      backgroundColor: palette.accent,
                      foregroundColor: palette.actionText,
                    ),
                    child: const Text('Save Rule'),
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

class _ConditionEditorRow extends StatelessWidget {
  final RuleCondition condition;
  final List accounts;
  final List<EmailFolder> folders;
  final List tags;
  final List<String> categories;
  final ValueChanged<RuleCondition> onChanged;
  final VoidCallback? onRemove;

  const _ConditionEditorRow({
    required this.condition,
    required this.accounts,
    required this.folders,
    required this.tags,
    required this.categories,
    required this.onChanged,
    this.onRemove,
  });

  static String _opLabel(RuleConditionField f, RuleConditionOperator op) {
    if (f == RuleConditionField.receivedDate) {
      return switch (op) {
        RuleConditionOperator.lt => 'Newer than (days / before)',
        RuleConditionOperator.gt => 'Older than (days / after)',
        _ => op.name,
      };
    }
    return switch (op) {
      RuleConditionOperator.contains => 'Contains',
      RuleConditionOperator.notContains => 'Does not contain',
      RuleConditionOperator.equals => 'Equals',
      RuleConditionOperator.notEquals => 'Not equals',
      RuleConditionOperator.startsWith => 'Starts with',
      RuleConditionOperator.endsWith => 'Ends with',
      RuleConditionOperator.regex => 'Regex',
      RuleConditionOperator.exact => 'Exact phrase',
      RuleConditionOperator.gt => 'Greater than',
      RuleConditionOperator.lt => 'Less than',
    };
  }

  @override
  Widget build(BuildContext context) {
    final isBooleanDropdown =
        condition.field == RuleConditionField.hasAttachment ||
        condition.field == RuleConditionField.importance ||
        condition.field == RuleConditionField.mailingList;
    final showOperator = !isBooleanDropdown &&
        condition.field != RuleConditionField.receivingAccount;

    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        children: [
          SizedBox(
            width: 165,
            child: DropdownButtonFormField<RuleConditionField>(
              initialValue: condition.field,
              isDense: true,
              isExpanded: true,
              decoration: const InputDecoration(border: OutlineInputBorder()),
              items: RuleConditionField.values
                  .map(
                    (f) => DropdownMenuItem(
                      value: f,
                      child: Text(
                        _fieldLabel(f),
                        style: const TextStyle(fontSize: 12),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                  )
                  .toList(),
              onChanged: (f) {
                if (f != null) {
                  var nextVal = condition.value;
                  var nextOp = condition.operator;
                  if (f == RuleConditionField.hasAttachment ||
                      f == RuleConditionField.mailingList) {
                    nextVal = 'true';
                    nextOp = RuleConditionOperator.equals;
                  } else if (f == RuleConditionField.importance) {
                    nextVal = 'important';
                    nextOp = RuleConditionOperator.equals;
                  } else if (f == RuleConditionField.category &&
                      !categories.contains(nextVal.toLowerCase())) {
                    nextVal = categories.first;
                    nextOp = RuleConditionOperator.equals;
                  } else if (f == RuleConditionField.folder &&
                      !folders.any((fld) => fld.id == nextVal)) {
                    nextVal = folders.isNotEmpty ? folders.first.id : '';
                    nextOp = RuleConditionOperator.equals;
                  } else if (f == RuleConditionField.receivingAccount &&
                      !accounts.any((a) => a.id == nextVal)) {
                    nextVal = accounts.isNotEmpty ? accounts.first.id as String : '';
                    nextOp = RuleConditionOperator.equals;
                  } else if (f == RuleConditionField.existingLabel &&
                      !tags.any((t) => t.id == nextVal)) {
                    nextVal = tags.isNotEmpty ? tags.first.id as String : '';
                    nextOp = RuleConditionOperator.equals;
                  }
                  onChanged(
                    RuleCondition(
                      field: f,
                      operator: nextOp,
                      value: nextVal,
                      caseSensitive: condition.caseSensitive,
                      negate: condition.negate,
                    ),
                  );
                }
              },
            ),
          ),
          if (showOperator) ...[
            const SizedBox(width: 6),
            SizedBox(
              width: 125,
              child: DropdownButtonFormField<RuleConditionOperator>(
                initialValue: condition.operator,
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: RuleConditionOperator.values
                    .map(
                      (op) => DropdownMenuItem(
                        value: op,
                        child: Text(
                          _opLabel(condition.field, op),
                          style: const TextStyle(fontSize: 11.5),
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    )
                    .toList(),
                onChanged: (op) {
                  if (op != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: op,
                        value: condition.value,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            ),
          ],
          const SizedBox(width: 6),
          if (condition.field == RuleConditionField.receivingAccount)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: accounts.any((a) => a.id == condition.value)
                    ? condition.value
                    : (accounts.isNotEmpty ? accounts.first.id as String : null),
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final a in accounts)
                    DropdownMenuItem(
                      value: a.id as String,
                      child: Text(
                        '${a.displayName} (${a.emailAddress})',
                        style: const TextStyle(fontSize: 12),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                ],
                onChanged: (val) {
                  if (val != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: RuleConditionOperator.equals,
                        value: val,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            )
          else if (condition.field == RuleConditionField.folder && folders.isNotEmpty)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: folders.any((f) => f.id == condition.value)
                    ? condition.value
                    : folders.first.id,
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final f in folders)
                    DropdownMenuItem(
                      value: f.id,
                      child: Text(
                        f.name,
                        style: const TextStyle(fontSize: 12),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                ],
                onChanged: (val) {
                  if (val != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: condition.operator,
                        value: val,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            )
          else if (condition.field == RuleConditionField.existingLabel && tags.isNotEmpty)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: tags.any((t) => t.id == condition.value)
                    ? condition.value
                    : tags.first.id as String,
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final t in tags)
                    DropdownMenuItem(
                      value: t.id as String,
                      child: Text(
                        t.name as String,
                        style: const TextStyle(fontSize: 12),
                      ),
                    ),
                ],
                onChanged: (val) {
                  if (val != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: condition.operator,
                        value: val,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            )
          else if (condition.field == RuleConditionField.category)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: categories.contains(condition.value.toLowerCase())
                    ? condition.value.toLowerCase()
                    : categories.first,
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final c in categories)
                    DropdownMenuItem(
                      value: c,
                      child: Text(
                        formatCategoryLabel(c),
                        style: const TextStyle(fontSize: 12),
                      ),
                    ),
                ],
                onChanged: (val) {
                  if (val != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: condition.operator,
                        value: val,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            )
          else if (!isBooleanDropdown)
            Expanded(
              child: TextFormField(
                initialValue: condition.value,
                decoration: InputDecoration(
                  isDense: true,
                  border: const OutlineInputBorder(),
                  hintText: switch (condition.field) {
                    RuleConditionField.messageSize => 'Size in KB (e.g. 500)',
                    RuleConditionField.bccAddress => 'BCC email address…',
                    RuleConditionField.attachmentType =>
                      'Extension or MIME (e.g. pdf, image)',
                    RuleConditionField.attachmentFilename =>
                      'Filename pattern…',
                    RuleConditionField.receivedDate =>
                      'Days (e.g. 7) or YYYY-MM-DD',
                    RuleConditionField.folder => 'Folder ID or name…',
                    RuleConditionField.spamStatus => 'clean or spam',
                    _ => 'Value to match…',
                  },
                ),
                onChanged: (val) => onChanged(
                  RuleCondition(
                    field: condition.field,
                    operator: condition.operator,
                    value: val,
                    caseSensitive: condition.caseSensitive,
                    negate: condition.negate,
                  ),
                ),
              ),
            )
          else
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: condition.field == RuleConditionField.importance
                    ? (condition.value == 'normal' ||
                              condition.value == 'false'
                          ? 'normal'
                          : 'important')
                    : (condition.value == 'false' ? 'false' : 'true'),
                isDense: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: condition.field == RuleConditionField.importance
                    ? const [
                        DropdownMenuItem(value: 'important', child: Text('Important')),
                        DropdownMenuItem(value: 'normal', child: Text('Normal')),
                      ]
                    : condition.field == RuleConditionField.mailingList
                    ? const [
                        DropdownMenuItem(value: 'true', child: Text('Is mailing list')),
                        DropdownMenuItem(value: 'false', child: Text('Not mailing list')),
                      ]
                    : const [
                        DropdownMenuItem(value: 'true', child: Text('Has attachment')),
                        DropdownMenuItem(value: 'false', child: Text('No attachment')),
                      ],
                onChanged: (v) {
                  if (v != null) {
                    onChanged(
                      RuleCondition(
                        field: condition.field,
                        operator: RuleConditionOperator.equals,
                        value: v,
                        caseSensitive: condition.caseSensitive,
                        negate: condition.negate,
                      ),
                    );
                  }
                },
              ),
            ),
          const SizedBox(width: 4),
          IconButton(
            tooltip: 'Negate (NOT) this condition',
            icon: Text(
              'NOT',
              style: TextStyle(
                fontSize: 10,
                fontWeight: FontWeight.w700,
                color: condition.negate
                    ? Theme.of(context).colorScheme.error
                    : Theme.of(context).disabledColor,
              ),
            ),
            onPressed: () => onChanged(
              RuleCondition(
                field: condition.field,
                operator: condition.operator,
                value: condition.value,
                caseSensitive: condition.caseSensitive,
                negate: !condition.negate,
              ),
            ),
          ),
          if (onRemove != null)
            IconButton(
              icon: const Icon(Icons.close_rounded, size: 16),
              onPressed: onRemove,
            ),
        ],
      ),
    );
  }
}

class _ActionEditorRow extends StatelessWidget {
  final RuleAction action;
  final List<EmailFolder> folders;
  final List tags;
  final List<String> categories;
  final Future<void> Function()? onAddCustomCategory;
  final ValueChanged<RuleAction> onChanged;
  final VoidCallback? onRemove;

  const _ActionEditorRow({
    required this.action,
    required this.folders,
    required this.tags,
    required this.categories,
    this.onAddCustomCategory,
    required this.onChanged,
    this.onRemove,
  });

  @override
  Widget build(BuildContext context) {
    final isFolderAction =
        action.type == RuleActionType.moveToFolder ||
        action.type == RuleActionType.copyToFolder;
    final isTagAction =
        action.type == RuleActionType.applyTag ||
        action.type == RuleActionType.removeTag;
    final isCategoryAction = action.type == RuleActionType.setCategory;
    final isForwardAction = action.type == RuleActionType.forwardTo;
    final isAutoReplyAction = action.type == RuleActionType.autoReply;

    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        children: [
          SizedBox(
            width: 190,
            child: DropdownButtonFormField<RuleActionType>(
              initialValue: action.type,
              isDense: true,
              isExpanded: true,
              decoration: const InputDecoration(border: OutlineInputBorder()),
              items: RuleActionType.values
                  .map(
                    (t) => DropdownMenuItem(
                      value: t,
                      child: Text(
                        _actionLabel(t),
                        style: const TextStyle(fontSize: 12),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                  )
                  .toList(),
              onChanged: (t) {
                if (t != null) {
                  var nextVal = action.value;
                  if ((t == RuleActionType.moveToFolder ||
                          t == RuleActionType.copyToFolder) &&
                      !folders.any((f) => f.id == nextVal)) {
                    nextVal = folders.isNotEmpty ? folders.first.id : '';
                  } else if ((t == RuleActionType.applyTag ||
                          t == RuleActionType.removeTag) &&
                      !tags.any((tg) => tg.id == nextVal)) {
                    nextVal = tags.isNotEmpty ? tags.first.id as String : '';
                  } else if (t == RuleActionType.setCategory &&
                      !categories.contains(nextVal.toLowerCase())) {
                    nextVal = categories.first;
                  }
                  onChanged(RuleAction(type: t, value: nextVal));
                }
              },
            ),
          ),
          const SizedBox(width: 8),
          if (isFolderAction)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: folders.any((f) => f.id == action.value)
                    ? action.value
                    : (folders.isNotEmpty ? folders.first.id : null),
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: folders
                    .map(
                      (f) => DropdownMenuItem(
                        value: f.id,
                        child: Text(
                          f.name,
                          style: const TextStyle(fontSize: 12),
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    )
                    .toList(),
                onChanged: (v) {
                  if (v != null) {
                    onChanged(RuleAction(type: action.type, value: v));
                  }
                },
              ),
            )
          else if (isTagAction)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: tags.any((t) => t.id == action.value)
                    ? action.value
                    : (tags.isNotEmpty ? tags.first.id as String : null),
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final t in tags)
                    DropdownMenuItem(
                      value: t.id as String,
                      child: Text(
                        t.name as String,
                        style: const TextStyle(fontSize: 12),
                      ),
                    ),
                ],
                onChanged: (v) {
                  if (v != null) {
                    onChanged(RuleAction(type: action.type, value: v));
                  }
                },
              ),
            )
          else if (isCategoryAction) ...[
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: categories.contains(action.value.toLowerCase())
                    ? action.value.toLowerCase()
                    : categories.first,
                isDense: true,
                isExpanded: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: [
                  for (final c in categories)
                    DropdownMenuItem(
                      value: c,
                      child: Text(
                        formatCategoryLabel(c),
                        style: const TextStyle(fontSize: 12),
                      ),
                    ),
                ],
                onChanged: (v) {
                  if (v != null) {
                    onChanged(RuleAction(type: action.type, value: v));
                  }
                },
              ),
            ),
            if (onAddCustomCategory != null) ...[
              const SizedBox(width: 4),
              TextButton(
                onPressed: onAddCustomCategory,
                child: const Text('+ Custom'),
              ),
            ],
          ] else if (isForwardAction || isAutoReplyAction)
            Expanded(
              child: TextFormField(
                initialValue: action.value,
                decoration: InputDecoration(
                  isDense: true,
                  border: const OutlineInputBorder(),
                  hintText: isAutoReplyAction
                      ? 'Auto-reply message text…'
                      : 'Forward to email address…',
                ),
                onChanged: (v) =>
                    onChanged(RuleAction(type: action.type, value: v)),
              ),
            )
          else
            const Spacer(),
          if (onRemove != null)
            IconButton(
              icon: const Icon(Icons.close_rounded, size: 16),
              onPressed: onRemove,
            ),
        ],
      ),
    );
  }
}

String _fieldLabel(RuleConditionField f) {
  switch (f) {
    case RuleConditionField.senderAddress:
      return 'Sender address';
    case RuleConditionField.senderDomain:
      return 'Sender domain';
    case RuleConditionField.recipientAddress:
      return 'Recipient (To)';
    case RuleConditionField.ccAddress:
      return 'CC address';
    case RuleConditionField.bccAddress:
      return 'BCC address';
    case RuleConditionField.subjectContains:
      return 'Subject contains';
    case RuleConditionField.subjectNotContains:
      return 'Subject does not contain';
    case RuleConditionField.bodyContains:
      return 'Body contains';
    case RuleConditionField.exactText:
      return 'Exact text match';
    case RuleConditionField.messageSize:
      return 'Message size (KB)';
    case RuleConditionField.receivedDate:
      return 'Received date';
    case RuleConditionField.hasAttachment:
      return 'Has attachment';
    case RuleConditionField.attachmentType:
      return 'Attachment type';
    case RuleConditionField.attachmentFilename:
      return 'Attachment filename';
    case RuleConditionField.existingLabel:
      return 'Existing label / tag';
    case RuleConditionField.importance:
      return 'Importance';
    case RuleConditionField.spamStatus:
      return 'Spam status';
    case RuleConditionField.mailingList:
      return 'Mailing list';
    case RuleConditionField.category:
      return 'Category';
    case RuleConditionField.folder:
      return 'Folder';
    case RuleConditionField.receivingAccount:
      return 'Receiving account';
    case RuleConditionField.headerContains:
      return 'Header / envelope';
  }
}

String _actionLabel(RuleActionType a) {
  switch (a) {
    case RuleActionType.moveToFolder:
      return 'Move to folder';
    case RuleActionType.copyToFolder:
      return 'Copy to folder';
    case RuleActionType.applyTag:
      return 'Apply tag / label';
    case RuleActionType.removeTag:
      return 'Remove tag / label';
    case RuleActionType.setCategory:
      return 'Set inbox category';
    case RuleActionType.markRead:
      return 'Mark as read';
    case RuleActionType.markUnread:
      return 'Mark as unread';
    case RuleActionType.star:
      return 'Star message';
    case RuleActionType.unstar:
      return 'Unstar message';
    case RuleActionType.markImportant:
      return 'Mark as important';
    case RuleActionType.deleteMessage:
      return 'Move to Trash / Delete';
    case RuleActionType.archive:
      return 'Archive';
    case RuleActionType.forwardTo:
      return 'Forward to address';
    case RuleActionType.autoReply:
      return 'Auto-reply (with safeguards)';
    case RuleActionType.stopProcessing:
      return 'Stop processing rules';
  }
}
