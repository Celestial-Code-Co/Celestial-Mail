import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import '../navigation/navigation_provider.dart';
import 'mail_provider.dart';
import 'rules_dialog.dart';
import 'workflows_dialog.dart';

class CommandPaletteItem {
  final String title;
  final String subtitle;
  final IconData icon;
  final VoidCallback onExecute;

  const CommandPaletteItem({
    required this.title,
    required this.subtitle,
    required this.icon,
    required this.onExecute,
  });
}

class CommandPaletteDialog extends ConsumerStatefulWidget {
  const CommandPaletteDialog({super.key});

  @override
  ConsumerState<CommandPaletteDialog> createState() =>
      _CommandPaletteDialogState();
}

class _CommandPaletteDialogState extends ConsumerState<CommandPaletteDialog> {
  final TextEditingController _ctrl = TextEditingController();
  String _query = '';

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailNotifier = ref.read(mailProvider.notifier);
    final navNotifier = ref.read(navigationProvider.notifier);

    final items = <CommandPaletteItem>[
      CommandPaletteItem(
        title: 'Compose New Email',
        subtitle: 'Open rich-text composer (Ctrl+N)',
        icon: Icons.edit_outlined,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.mail);
          mailNotifier.openCompose();
        },
      ),
      CommandPaletteItem(
        title: 'Synchronize All Accounts',
        subtitle: 'Send & Receive across connected accounts (F9)',
        icon: Icons.sync_rounded,
        onExecute: () {
          Navigator.pop(context);
          mailNotifier.triggerSendReceive();
        },
      ),
      CommandPaletteItem(
        title: 'Mail Rules & Debugger',
        subtitle: 'Create rules, preview matches, detect conflicts, inspect logs',
        icon: Icons.rule_rounded,
        onExecute: () {
          Navigator.pop(context);
          showDialog(context: context, builder: (_) => const RulesDialog());
        },
      ),
      CommandPaletteItem(
        title: 'Automation & Workflows Builder',
        subtitle: 'Manage triggers, invoice extraction pipelines, approvals',
        icon: Icons.account_tree_rounded,
        onExecute: () {
          Navigator.pop(context);
          showDialog(context: context, builder: (_) => const WorkflowsDialog());
        },
      ),
      CommandPaletteItem(
        title: 'Execution History',
        subtitle: 'Inspect workflow executions, rule logs, and conflict checks',
        icon: Icons.history_rounded,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.executionHistory);
        },
      ),
      CommandPaletteItem(
        title: 'Advanced Search & Saved Searches',
        subtitle: 'Search with operators, attachment types, and date ranges',
        icon: Icons.manage_search_rounded,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.mail);
          mailNotifier.openAdvancedSearch();
        },
      ),
      CommandPaletteItem(
        title: 'Toggle Conversation Threading',
        subtitle: 'Group messages into conversation threads',
        icon: Icons.forum_outlined,
        onExecute: () {
          Navigator.pop(context);
          mailNotifier.toggleThreadGrouping();
        },
      ),
      CommandPaletteItem(
        title: 'View Snoozed Emails',
        subtitle: 'Inspect snoozed messages awaiting wake-up',
        icon: Icons.snooze_rounded,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.mail);
          mailNotifier.selectFolder('uf_snoozed');
        },
      ),
      CommandPaletteItem(
        title: 'Storage & .cst Archive Diagnostics',
        subtitle: 'Inspect .cst encryption, duplicates, and orphaned files',
        icon: Icons.storage_rounded,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.openSettings(tab: 'storage');
        },
      ),
      CommandPaletteItem(
        title: 'Contacts Directory',
        subtitle: 'Browse contacts, groups, and auto-extracted addresses',
        icon: Icons.contacts_outlined,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.contacts);
        },
      ),
      CommandPaletteItem(
        title: 'Calendar & ICS Events',
        subtitle: 'Open local calendar and meeting schedules',
        icon: Icons.calendar_month_outlined,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.calendar);
        },
      ),
      CommandPaletteItem(
        title: 'Tasks & Action Items',
        subtitle: 'Open tasks linked to conversations',
        icon: Icons.check_circle_outline_rounded,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.setSection(NavSection.tasks);
        },
      ),
      CommandPaletteItem(
        title: 'Privacy & Security Settings',
        subtitle: 'Remote images, tracking protection, app lock, encryption',
        icon: Icons.shield_outlined,
        onExecute: () {
          Navigator.pop(context);
          navNotifier.openSettings(tab: 'privacy');
        },
      ),
    ];

    final filtered = _query.trim().isEmpty
        ? items
        : items
            .where(
              (i) =>
                  i.title.toLowerCase().contains(_query.toLowerCase()) ||
                  i.subtitle.toLowerCase().contains(_query.toLowerCase()),
            )
            .toList();

    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: SizedBox(
        width: 560,
        height: 440,
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
              child: TextField(
                controller: _ctrl,
                autofocus: true,
                onChanged: (v) => setState(() => _query = v),
                onSubmitted: (_) {
                  if (filtered.isNotEmpty) filtered.first.onExecute();
                },
                decoration: InputDecoration(
                  prefixIcon: Icon(Icons.terminal_rounded, color: palette.accent),
                  hintText: 'Type a command (e.g. workflow, .cst, rules, snooze)…',
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
              ),
            ),
            Expanded(
              child: ListView.builder(
                itemCount: filtered.length,
                itemBuilder: (_, idx) {
                  final item = filtered[idx];
                  return ListTile(
                    leading: Icon(item.icon, color: palette.accent, size: 20),
                    title: Text(
                      item.title,
                      style: TextStyle(
                        color: palette.text,
                        fontWeight: FontWeight.w600,
                        fontSize: 13.5,
                      ),
                    ),
                    subtitle: Text(
                      item.subtitle,
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                    onTap: item.onExecute,
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }
}
