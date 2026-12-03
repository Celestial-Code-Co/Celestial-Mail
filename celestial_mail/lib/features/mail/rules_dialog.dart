import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_folder.dart';
import '../../core/rules/mail_rule.dart';
import '../../core/theme/celestial_colors.dart';
import 'mail_provider.dart';

class RulesDialog extends ConsumerWidget {
  final String? initialSender;

  const RulesDialog({super.key, this.initialSender});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 720,
        height: 580,
        child: Padding(
          padding: const EdgeInsets.all(20),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Icon(Icons.rule_rounded, color: palette.accent, size: 20),
                  const SizedBox(width: 8),
                  Text(
                    'Mail Rules',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 18,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  IconButton(
                    icon: Icon(Icons.close_rounded, color: palette.muted),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              Expanded(
                child: SingleChildScrollView(
                  child: RulesManagementPanel(initialSender: initialSender),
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

  const RulesManagementPanel({super.key, this.initialSender});

  @override
  ConsumerState<RulesManagementPanel> createState() =>
      _RulesManagementPanelState();
}

class _RulesManagementPanelState extends ConsumerState<RulesManagementPanel> {
  bool _isRunning = false;
  String? _runStatus;
  List<String> _runErrors = const [];
  List<String> _runNotes = const [];

  @override
  void initState() {
    super.initState();
    if (widget.initialSender != null && widget.initialSender!.isNotEmpty) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          _openRuleEditor(initialSender: widget.initialSender);
        }
      });
    }
  }

  Future<void> _openRuleEditor({
    MailRule? existing,
    String? initialSender,
  }) async {
    final saved = await showDialog<MailRule>(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.6),
      builder: (_) =>
          _RuleEditorDialog(existing: existing, initialSender: initialSender),
    );
    if (saved != null) {
      await ref.read(rulesProvider.notifier).saveRule(saved);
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

  String _summarizeRule(MailRule rule) {
    final joiner = rule.matchAll ? ' AND ' : ' OR ';
    final conds = rule.conditions
        .map((c) => '${_fieldLabel(c.field)} "${c.value}"')
        .join(joiner);
    final acts = rule.actions.map((a) => _actionLabel(a.type)).join(', ');
    return 'If $conds → $acts${rule.stopProcessing ? ' (Stop)' : ''}';
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final rules = ref.watch(rulesProvider);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 10,
          runSpacing: 8,
          children: [
            ElevatedButton.icon(
              onPressed: () => _openRuleEditor(),
              icon: const Icon(Icons.add_rounded, size: 16),
              label: const Text('New Rule'),
              style: ElevatedButton.styleFrom(
                backgroundColor: palette.accent,
                foregroundColor: palette.actionText,
                elevation: 0,
              ),
            ),
            OutlinedButton.icon(
              onPressed: _isRunning || rules.isEmpty
                  ? null
                  : () => _runRules('folder'),
              icon: const Icon(Icons.play_arrow_rounded, size: 16),
              label: const Text('Run on Current Folder'),
            ),
            OutlinedButton.icon(
              onPressed: _isRunning || rules.isEmpty
                  ? null
                  : () => _runRules('all'),
              icon: const Icon(Icons.playlist_play_rounded, size: 16),
              label: const Text('Run on All Mail'),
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
        const SizedBox(height: 12),
        if (rules.isEmpty)
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(16),
            decoration: BoxDecoration(
              color: palette.content,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: palette.border),
            ),
            child: Text(
              'No mail rules configured yet. Rules run automatically when new messages arrive during sync, and can also be run manually on existing folders.',
              style: TextStyle(color: palette.muted, fontSize: 12),
            ),
          )
        else
          Column(
            children: [
              for (int i = 0; i < rules.length; i++)
                _RuleRowCard(
                  rule: rules[i],
                  summary: _summarizeRule(rules[i]),
                  canMoveUp: i > 0,
                  canMoveDown: i < rules.length - 1,
                  palette: palette,
                  onToggle: (val) => ref
                      .read(rulesProvider.notifier)
                      .saveRule(rules[i].copyWith(enabled: val)),
                  onMoveUp: () =>
                      ref.read(rulesProvider.notifier).moveRule(i, i - 1),
                  onMoveDown: () =>
                      ref.read(rulesProvider.notifier).moveRule(i, i + 1),
                  onEdit: () => _openRuleEditor(existing: rules[i]),
                  onDelete: () =>
                      ref.read(rulesProvider.notifier).deleteRule(rules[i].id),
                ),
            ],
          ),
      ],
    );
  }
}

class _RuleRowCard extends StatelessWidget {
  final MailRule rule;
  final String summary;
  final bool canMoveUp;
  final bool canMoveDown;
  final CelestialThemePalette palette;
  final ValueChanged<bool> onToggle;
  final VoidCallback onMoveUp;
  final VoidCallback onMoveDown;
  final VoidCallback onEdit;
  final VoidCallback onDelete;

  const _RuleRowCard({
    required this.rule,
    required this.summary,
    required this.canMoveUp,
    required this.canMoveDown,
    required this.palette,
    required this.onToggle,
    required this.onMoveUp,
    required this.onMoveDown,
    required this.onEdit,
    required this.onDelete,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: palette.border),
      ),
      child: Row(
        children: [
          Switch(value: rule.enabled, onChanged: onToggle),
          const SizedBox(width: 8),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  rule.name,
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  summary,
                  style: TextStyle(color: palette.muted, fontSize: 11.5),
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
            ),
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

class _RuleEditorDialog extends ConsumerStatefulWidget {
  final MailRule? existing;
  final String? initialSender;

  const _RuleEditorDialog({this.existing, this.initialSender});

  @override
  ConsumerState<_RuleEditorDialog> createState() => _RuleEditorDialogState();
}

class _RuleEditorDialogState extends ConsumerState<_RuleEditorDialog> {
  late final TextEditingController _nameCtrl;
  late bool _matchAll;
  late bool _stopProcessing;
  late List<RuleCondition> _conditions;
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
    _matchAll = e?.matchAll ?? true;
    _stopProcessing = e?.stopProcessing ?? false;
    _conditions = e != null
        ? List<RuleCondition>.from(e.conditions)
        : [
            RuleCondition(
              field: RuleConditionField.senderAddress,
              value: widget.initialSender ?? '',
            ),
          ];
    _actions = e != null
        ? List<RuleAction>.from(e.actions)
        : [const RuleAction(type: RuleActionType.markRead)];
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    super.dispose();
  }

  void _save() {
    final name = _nameCtrl.text.trim();
    if (name.isEmpty) {
      setState(() => _error = 'Rule name is required.');
      return;
    }
    if (_conditions.isEmpty) {
      setState(() => _error = 'Add at least one condition.');
      return;
    }
    if (_actions.isEmpty) {
      setState(() => _error = 'Add at least one action.');
      return;
    }
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final id = widget.existing?.id ?? 'rule_$now';
    Navigator.of(context).pop(
      MailRule(
        id: id,
        name: name,
        enabled: widget.existing?.enabled ?? true,
        priority: widget.existing?.priority ?? 0,
        matchAll: _matchAll,
        conditions: _conditions,
        actions: _actions,
        stopProcessing: _stopProcessing,
        createdAt: widget.existing?.createdAt ?? now,
        updatedAt: now,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final allFolders = <EmailFolder>[
      for (final acc in mailState.accounts) ...acc.folders,
    ];

    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 680,
        height: 600,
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
              TextField(
                controller: _nameCtrl,
                decoration: const InputDecoration(
                  labelText: 'Rule Name',
                  border: OutlineInputBorder(),
                  isDense: true,
                ),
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
                          SegmentedButton<bool>(
                            segments: const [
                              ButtonSegment(value: true, label: Text('Match ALL (AND)')),
                              ButtonSegment(value: false, label: Text('Match ANY (OR)')),
                            ],
                            selected: {_matchAll},
                            onSelectionChanged: (s) =>
                                setState(() => _matchAll = s.first),
                          ),
                        ],
                      ),
                      const SizedBox(height: 8),
                      for (int i = 0; i < _conditions.length; i++)
                        _ConditionEditorRow(
                          condition: _conditions[i],
                          accounts: mailState.accounts,
                          onChanged: (c) => setState(() => _conditions[i] = c),
                          onRemove: _conditions.length > 1
                              ? () => setState(() => _conditions.removeAt(i))
                              : null,
                        ),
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
  final ValueChanged<RuleCondition> onChanged;
  final VoidCallback? onRemove;

  const _ConditionEditorRow({
    required this.condition,
    required this.accounts,
    required this.onChanged,
    this.onRemove,
  });

  @override
  Widget build(BuildContext context) {
    final needsValue =
        condition.field != RuleConditionField.hasAttachment &&
        condition.field != RuleConditionField.importance;

    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        children: [
          SizedBox(
            width: 190,
            child: DropdownButtonFormField<RuleConditionField>(
              initialValue: condition.field,
              isDense: true,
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
                  onChanged(
                    RuleCondition(
                      field: f,
                      operator: condition.operator,
                      value: f == RuleConditionField.hasAttachment
                          ? 'true'
                          : condition.value,
                    ),
                  );
                }
              },
            ),
          ),
          const SizedBox(width: 8),
          if (condition.field == RuleConditionField.receivingAccount)
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: accounts.any((a) => a.id == condition.value)
                    ? condition.value
                    : (accounts.isNotEmpty ? accounts.first.id as String : null),
                isDense: true,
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
                      ),
                    );
                  }
                },
              ),
            )
          else if (needsValue)
            Expanded(
              child: TextFormField(
                initialValue: condition.value,
                decoration: InputDecoration(
                  isDense: true,
                  border: const OutlineInputBorder(),
                  hintText: condition.field == RuleConditionField.messageSize
                      ? 'Size in KB (e.g. 500)'
                      : 'Value to match…',
                ),
                onChanged: (val) => onChanged(
                  RuleCondition(
                    field: condition.field,
                    operator: condition.operator,
                    value: val,
                  ),
                ),
              ),
            )
          else
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: condition.value == 'false' || condition.value == 'normal'
                    ? (condition.field == RuleConditionField.importance ? 'normal' : 'false')
                    : (condition.field == RuleConditionField.importance ? 'important' : 'true'),
                isDense: true,
                decoration: const InputDecoration(border: OutlineInputBorder()),
                items: condition.field == RuleConditionField.importance
                    ? const [
                        DropdownMenuItem(value: 'important', child: Text('Important')),
                        DropdownMenuItem(value: 'normal', child: Text('Normal')),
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
                      ),
                    );
                  }
                },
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
  final ValueChanged<RuleAction> onChanged;
  final VoidCallback? onRemove;

  const _ActionEditorRow({
    required this.action,
    required this.folders,
    required this.tags,
    required this.onChanged,
    this.onRemove,
  });

  @override
  Widget build(BuildContext context) {
    final isFolderAction =
        action.type == RuleActionType.moveToFolder ||
        action.type == RuleActionType.copyToFolder;
    final isTagAction = action.type == RuleActionType.applyTag;
    final isForwardAction = action.type == RuleActionType.forwardTo;

    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        children: [
          SizedBox(
            width: 190,
            child: DropdownButtonFormField<RuleActionType>(
              initialValue: action.type,
              isDense: true,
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
                  onChanged(RuleAction(type: t, value: action.value));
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
          else if (isForwardAction)
            Expanded(
              child: TextFormField(
                initialValue: action.value,
                decoration: const InputDecoration(
                  isDense: true,
                  border: OutlineInputBorder(),
                  hintText: 'Forward to email address…',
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
    case RuleConditionField.subjectContains:
      return 'Subject contains';
    case RuleConditionField.subjectNotContains:
      return 'Subject does not contain';
    case RuleConditionField.bodyContains:
      return 'Body contains';
    case RuleConditionField.messageSize:
      return 'Message size (KB)';
    case RuleConditionField.hasAttachment:
      return 'Has attachment';
    case RuleConditionField.importance:
      return 'Importance';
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
      return 'Apply tag / category';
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
    case RuleActionType.stopProcessing:
      return 'Stop processing rules';
  }
}
