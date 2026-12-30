import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import 'mail_provider.dart';

class WorkflowsDialog extends ConsumerStatefulWidget {
  const WorkflowsDialog({super.key});

  @override
  ConsumerState<WorkflowsDialog> createState() => _WorkflowsDialogState();
}

class _WorkflowsDialogState extends ConsumerState<WorkflowsDialog> {
  List<Map<String, dynamic>> _workflows = [];
  List<Map<String, dynamic>> _templates = [];
  List<Map<String, dynamic>> _executions = [];
  bool _loading = true;
  int _tab = 0; // 0 = Workflows, 1 = Templates, 2 = Execution History

  @override
  void initState() {
    super.initState();
    _loadAll();
  }

  Future<void> _loadAll() async {
    final repo = ref.read(mailRepositoryProvider);
    try {
      final results = await Future.wait([
        repo.getWorkflows(),
        repo.getWorkflowTemplates(),
        repo.getWorkflowExecutions(limit: 50),
      ]);
      if (!mounted) return;
      setState(() {
        _workflows = results[0];
        _templates = results[1];
        _executions = results[2];
        _loading = false;
      });
    } catch (_) {
      if (mounted) setState(() => _loading = false);
    }
  }

  Future<void> _installTemplate(Map<String, dynamic> tpl) async {
    final copy = Map<String, dynamic>.from(tpl);
    copy['id'] = 'wf_${DateTime.now().millisecondsSinceEpoch}';
    copy['enabled'] = true;
    await ref.read(mailRepositoryProvider).saveWorkflow(copy);
    await _loadAll();
    if (mounted) {
      setState(() => _tab = 0);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Installed workflow "${tpl['name']}".')),
      );
    }
  }

  Future<void> _openVisualBuilder({Map<String, dynamic>? existing}) async {
    final palette = CelestialThemePalette.of(context);
    final nameCtrl = TextEditingController(
      text: existing?['name']?.toString() ?? 'New Automation Workflow',
    );
    final descCtrl = TextEditingController(
      text: existing?['description']?.toString() ?? '',
    );
    String trigger = existing?['trigger_type']?.toString() ?? 'new_message';
    final steps = List<Map<String, dynamic>>.from(
      (existing?['steps'] as List<dynamic>? ?? const []).map(
        (s) => Map<String, dynamic>.from(s as Map),
      ),
    );
    if (steps.isEmpty) {
      steps.add({
        'id': 'step_${DateTime.now().millisecondsSinceEpoch}',
        'step_type': 'condition_branch',
        'label': 'Detect keyword',
        'config_json': '{"keywords":["invoice"]}',
        'delay_seconds': 0,
        'requires_approval': false,
      });
    }

    final saved = await showDialog<Map<String, dynamic>>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setS) => AlertDialog(
          backgroundColor: palette.content,
          title: const Text('Visual Workflow Builder'),
          content: SizedBox(
            width: 580,
            height: 440,
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  TextField(
                    controller: nameCtrl,
                    decoration: const InputDecoration(
                      labelText: 'Workflow Name',
                      border: OutlineInputBorder(),
                    ),
                  ),
                  const SizedBox(height: 10),
                  TextField(
                    controller: descCtrl,
                    decoration: const InputDecoration(
                      labelText: 'Description',
                      border: OutlineInputBorder(),
                    ),
                  ),
                  const SizedBox(height: 10),
                  DropdownButtonFormField<String>(
                    initialValue: trigger,
                    decoration: const InputDecoration(
                      labelText: 'Trigger',
                      border: OutlineInputBorder(),
                    ),
                    items: const [
                      DropdownMenuItem(
                        value: 'new_message',
                        child: Text('New incoming message'),
                      ),
                      DropdownMenuItem(
                        value: 'rule_matched',
                        child: Text('Rule matched'),
                      ),
                      DropdownMenuItem(
                        value: 'manual',
                        child: Text('Manual run'),
                      ),
                      DropdownMenuItem(
                        value: 'scheduled',
                        child: Text('Scheduled'),
                      ),
                    ],
                    onChanged: (v) {
                      if (v != null) setS(() => trigger = v);
                    },
                  ),
                  const SizedBox(height: 14),
                  Row(
                    children: [
                      Text(
                        'Pipeline Steps (${steps.length})',
                        style: TextStyle(
                          color: palette.text,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                      const Spacer(),
                      PopupMenuButton<String>(
                        onSelected: (stepType) {
                          setS(() {
                            steps.add({
                              'id': 'step_${DateTime.now().microsecondsSinceEpoch}',
                              'step_type': stepType,
                              'label': stepType.replaceAll('_', ' '),
                              'config_json': '{}',
                              'delay_seconds': 0,
                              'requires_approval': stepType == 'manual_approval',
                            });
                          });
                        },
                        itemBuilder: (_) => const [
                          PopupMenuItem(
                            value: 'condition_branch',
                            child: Text('Condition Branch'),
                          ),
                          PopupMenuItem(
                            value: 'apply_label',
                            child: Text('Apply Label'),
                          ),
                          PopupMenuItem(
                            value: 'set_category',
                            child: Text('Set Category'),
                          ),
                          PopupMenuItem(
                            value: 'extract_invoice',
                            child: Text('Extract Invoice'),
                          ),
                          PopupMenuItem(
                            value: 'save_attachments',
                            child: Text('Save Attachments'),
                          ),
                          PopupMenuItem(
                            value: 'create_purchase_record',
                            child: Text('Create Purchase Record'),
                          ),
                          PopupMenuItem(
                            value: 'create_task',
                            child: Text('Create Task'),
                          ),
                          PopupMenuItem(
                            value: 'manual_approval',
                            child: Text('Manual Approval Gate'),
                          ),
                          PopupMenuItem(
                            value: 'notify_user',
                            child: Text('Notify User'),
                          ),
                        ],
                        child: Text(
                          '+ Add Step',
                          style: TextStyle(
                            color: palette.accent,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  for (int i = 0; i < steps.length; i++)
                    Container(
                      margin: const EdgeInsets.only(bottom: 8),
                      padding: const EdgeInsets.all(10),
                      decoration: BoxDecoration(
                        color: palette.soft,
                        borderRadius: BorderRadius.circular(8),
                        border: Border.all(color: palette.border),
                      ),
                      child: Row(
                        children: [
                          CircleAvatar(
                            radius: 11,
                            backgroundColor: palette.accent,
                            child: Text(
                              '${i + 1}',
                              style: TextStyle(
                                fontSize: 11,
                                color: palette.actionText,
                              ),
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  steps[i]['label']?.toString() ?? '',
                                  style: TextStyle(
                                    color: palette.text,
                                    fontWeight: FontWeight.w600,
                                    fontSize: 12.5,
                                  ),
                                ),
                                Text(
                                  '${steps[i]['step_type']} · ${steps[i]['config_json']}',
                                  style: TextStyle(
                                    color: palette.muted,
                                    fontSize: 11,
                                  ),
                                ),
                              ],
                            ),
                          ),
                          IconButton(
                            icon: Icon(
                              Icons.delete_outline,
                              size: 16,
                              color: palette.muted,
                            ),
                            onPressed: () => setS(() => steps.removeAt(i)),
                          ),
                        ],
                      ),
                    ),
                ],
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: const Text('Cancel'),
            ),
            ElevatedButton(
              onPressed: () {
                final now = DateTime.now().millisecondsSinceEpoch;
                Navigator.pop(ctx, {
                  'id': existing?['id'] ?? 'wf_$now',
                  'name': nameCtrl.text.trim().isEmpty
                      ? 'Workflow'
                      : nameCtrl.text.trim(),
                  'description': descCtrl.text.trim(),
                  'enabled': existing?['enabled'] ?? true,
                  'trigger_type': trigger,
                  'trigger_config_json': '{}',
                  'steps': steps,
                  'retry_max': 2,
                  'created_at': existing?['created_at'] ?? now,
                  'updated_at': now,
                });
              },
              child: const Text('Save Workflow'),
            ),
          ],
        ),
      ),
    );
    nameCtrl.dispose();
    descCtrl.dispose();
    if (saved != null) {
      await ref.read(mailRepositoryProvider).saveWorkflow(saved);
      await _loadAll();
    }
  }

  Future<void> _exportWorkflows() async {
    final jsonText = const JsonEncoder.withIndent('  ').convert(_workflows);
    await Clipboard.setData(ClipboardData(text: jsonText));
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Workflows JSON copied to clipboard.')),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);

    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 780,
        height: 580,
        child: Padding(
          padding: const EdgeInsets.all(20),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  Icon(Icons.account_tree_rounded, color: palette.accent),
                  const SizedBox(width: 8),
                  Text(
                    'Automation & Workflows',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 18,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                  const Spacer(),
                  OutlinedButton.icon(
                    onPressed: _exportWorkflows,
                    icon: const Icon(Icons.upload_file_outlined, size: 15),
                    label: const Text('Export JSON'),
                  ),
                  const SizedBox(width: 8),
                  ElevatedButton.icon(
                    onPressed: () => _openVisualBuilder(),
                    icon: const Icon(Icons.add_rounded, size: 16),
                    label: const Text('Build Workflow'),
                  ),
                  const SizedBox(width: 8),
                  IconButton(
                    icon: Icon(Icons.close_rounded, color: palette.muted),
                    onPressed: () => Navigator.pop(context),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              Row(
                children: [
                  ChoiceChip(
                    label: Text('My Workflows (${_workflows.length})'),
                    selected: _tab == 0,
                    onSelected: (_) => setState(() => _tab = 0),
                  ),
                  const SizedBox(width: 8),
                  ChoiceChip(
                    label: Text('Templates (${_templates.length})'),
                    selected: _tab == 1,
                    onSelected: (_) => setState(() => _tab = 1),
                  ),
                  const SizedBox(width: 8),
                  ChoiceChip(
                    label: Text('Execution History (${_executions.length})'),
                    selected: _tab == 2,
                    onSelected: (_) => setState(() => _tab = 2),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              Expanded(
                child: _loading
                    ? const Center(child: CircularProgressIndicator())
                    : _tab == 0
                    ? _buildWorkflowsList(palette, mailState.selectedMessage?.id)
                    : _tab == 1
                    ? _buildTemplatesList(palette)
                    : _buildExecutionsList(palette),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildWorkflowsList(
    CelestialThemePalette palette,
    String? selectedMsgId,
  ) {
    if (_workflows.isEmpty) {
      return Center(
        child: Text(
          'No workflows configured yet. Install a template or click "Build Workflow".',
          style: TextStyle(color: palette.muted),
        ),
      );
    }
    return ListView.builder(
      itemCount: _workflows.length,
      itemBuilder: (_, idx) {
        final wf = _workflows[idx];
        final steps = (wf['steps'] as List<dynamic>? ?? const []);
        return Container(
          margin: const EdgeInsets.only(bottom: 10),
          padding: const EdgeInsets.all(14),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: palette.border),
          ),
          child: Row(
            children: [
              Switch(
                value: wf['enabled'] == true,
                onChanged: (v) async {
                  final updated = Map<String, dynamic>.from(wf);
                  updated['enabled'] = v;
                  await ref.read(mailRepositoryProvider).saveWorkflow(updated);
                  await _loadAll();
                },
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      wf['name']?.toString() ?? '',
                      style: TextStyle(
                        color: palette.text,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    Text(
                      '${wf['trigger_type']} · ${steps.length} step(s) · ${wf['description'] ?? ''}',
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                  ],
                ),
              ),
              if (selectedMsgId != null)
                TextButton.icon(
                  onPressed: () async {
                    await ref
                        .read(mailRepositoryProvider)
                        .runWorkflow(wf['id'].toString(), selectedMsgId);
                    await _loadAll();
                    if (mounted) setState(() => _tab = 2);
                  },
                  icon: const Icon(Icons.play_arrow_rounded, size: 16),
                  label: const Text('Run on Selected'),
                ),
              IconButton(
                icon: const Icon(Icons.edit_outlined, size: 17),
                onPressed: () => _openVisualBuilder(existing: wf),
              ),
              IconButton(
                icon: const Icon(Icons.delete_outline, size: 17),
                onPressed: () async {
                  await ref
                      .read(mailRepositoryProvider)
                      .deleteWorkflow(wf['id'].toString());
                  await _loadAll();
                },
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildTemplatesList(CelestialThemePalette palette) {
    return ListView.builder(
      itemCount: _templates.length,
      itemBuilder: (_, idx) {
        final tpl = _templates[idx];
        return Container(
          margin: const EdgeInsets.only(bottom: 10),
          padding: const EdgeInsets.all(14),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: palette.border),
          ),
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      tpl['name']?.toString() ?? '',
                      style: TextStyle(
                        color: palette.text,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      tpl['description']?.toString() ?? '',
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                  ],
                ),
              ),
              ElevatedButton(
                onPressed: () => _installTemplate(tpl),
                child: const Text('Use Template'),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildExecutionsList(CelestialThemePalette palette) {
    if (_executions.isEmpty) {
      return Center(
        child: Text(
          'No workflow executions recorded yet.',
          style: TextStyle(color: palette.muted),
        ),
      );
    }
    return ListView.builder(
      itemCount: _executions.length,
      itemBuilder: (_, idx) {
        final ex = _executions[idx];
        final status = ex['status']?.toString() ?? 'completed';
        final logs = (ex['logs'] as List<dynamic>? ?? const [])
            .map((e) => e.toString())
            .join(' → ');
        return Container(
          margin: const EdgeInsets.only(bottom: 8),
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border),
          ),
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      '${ex['workflow_name']} · [$status]',
                      style: TextStyle(
                        color: palette.text,
                        fontWeight: FontWeight.w600,
                        fontSize: 12.5,
                      ),
                    ),
                    const SizedBox(height: 3),
                    Text(
                      logs,
                      style: TextStyle(color: palette.muted, fontSize: 11.5),
                    ),
                  ],
                ),
              ),
              if (status == 'waiting_approval')
                ElevatedButton(
                  onPressed: () async {
                    await ref
                        .read(mailRepositoryProvider)
                        .approveWorkflowExecution(ex['id'].toString());
                    await _loadAll();
                  },
                  child: const Text('Approve Step'),
                ),
            ],
          ),
        );
      },
    );
  }
}
