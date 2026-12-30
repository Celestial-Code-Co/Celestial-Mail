import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import '../../core/theme/celestial_glass.dart';
import '../../core/widgets/celestial_button.dart';
import 'command_palette_dialog.dart';
import 'mail_provider.dart';
import 'rules_dialog.dart';
import 'workflows_dialog.dart';

class MailToolbar extends ConsumerWidget {
  const MailToolbar({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final hasSelection = mailState.selectedMessage != null;
    final selectedMsg = mailState.selectedMessage;
    final selectedMessageAccount = selectedMsg == null
        ? null
        : mailState.accounts
              .where((account) => account.id == selectedMsg.accountId)
              .firstOrNull;

    return CelestialGlassPanel(
      borderRadius: 14,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
      child: Row(
        children: [
          // Compose Button
          CelestialButton(
            label: '+ New message',
            icon: const Icon(
              Icons.edit_outlined,
              size: 16,
              color: Colors.white,
            ),
            style: CelestialButtonStyle.primary,
            onPressed: () {
              ref.read(mailProvider.notifier).setComposeOpen(true);
            },
          ),

          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10),
            child: Container(
              width: 1,
              height: 24,
              color: palette.line.withValues(alpha: 0.4),
            ),
          ),

          // Message Actions
          CelestialButton(
            label: 'Archive',
            icon: Icon(Icons.archive_outlined, size: 15, color: palette.text),
            onPressed: hasSelection
                ? () => ref
                      .read(mailProvider.notifier)
                      .archiveMessage(selectedMsg!.id)
                : null,
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: 'Delete',
            icon: Icon(
              Icons.delete_outline_rounded,
              size: 15,
              color: palette.text,
            ),
            onPressed: hasSelection
                ? () => ref
                      .read(mailProvider.notifier)
                      .deleteMessage(selectedMsg!.id)
                : null,
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: selectedMsg?.isRead == true ? 'Mark unread' : 'Mark read',
            icon: Icon(
              selectedMsg?.isRead == true
                  ? Icons.mark_email_unread_outlined
                  : Icons.mark_email_read_outlined,
              size: 15,
              color: palette.text,
            ),
            onPressed: hasSelection
                ? () => ref
                      .read(mailProvider.notifier)
                      .markAsRead(selectedMsg!.id, !selectedMsg.isRead)
                : null,
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: selectedMsg?.isStarred == true ? 'Unstar' : 'Star',
            icon: Icon(
              selectedMsg?.isStarred == true
                  ? Icons.star_rounded
                  : Icons.star_border_rounded,
              size: 15,
              color: selectedMsg?.isStarred == true
                  ? Colors.amber
                  : palette.text,
            ),
            onPressed: hasSelection
                ? () => ref
                      .read(mailProvider.notifier)
                      .toggleStar(selectedMsg!.id)
                : null,
          ),

          const SizedBox(width: 6),

          // Move Dropdown menu
          PopupMenuButton<String>(
            tooltip: 'Move message to folder',
            enabled: hasSelection,
            color: palette.glassTint,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(12),
              side: BorderSide(color: palette.border),
            ),
            onSelected: (folderId) {
              if (selectedMsg != null) {
                ref
                    .read(mailProvider.notifier)
                    .moveMessage(selectedMsg.id, folderId);
              }
            },
            itemBuilder: (context) => [
              PopupMenuItem(
                enabled: false,
                child: Text(
                  'MOVE TO',
                  style: TextStyle(
                    fontSize: 10,
                    fontWeight: FontWeight.bold,
                    color: palette.muted,
                  ),
                ),
              ),
              ...?selectedMessageAccount?.folders
                  .where((f) => f.id != selectedMsg?.folderId)
                  .map(
                    (f) => PopupMenuItem(
                      value: f.id,
                      child: Row(
                        children: [
                          Icon(f.icon, size: 16, color: palette.text),
                          const SizedBox(width: 8),
                          Text(
                            f.name,
                            style: TextStyle(color: palette.text, fontSize: 12),
                          ),
                        ],
                      ),
                    ),
                  ),
            ],
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(8),
                color: palette.glassTint.withValues(alpha: 0.5),
                border: Border.all(color: palette.border.withValues(alpha: 0.5)),
              ),
              child: Row(
                children: [
                  Icon(
                    Icons.drive_file_move_outlined,
                    size: 15,
                    color: palette.text,
                  ),
                  const SizedBox(width: 6),
                  Text(
                    'Move',
                    style: TextStyle(
                      fontSize: 12,
                      color: palette.text,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ],
              ),
            ),
          ),

          const SizedBox(width: 6),

          // Label / Tag Dropdown menu
          PopupMenuButton<String>(
            tooltip: 'Tag message',
            enabled: hasSelection,
            color: palette.glassTint,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(12),
              side: BorderSide(color: palette.border),
            ),
            onSelected: (tagId) {
              if (selectedMsg != null) {
                ref
                    .read(mailProvider.notifier)
                    .toggleTag(selectedMsg.id, tagId);
              }
            },
            itemBuilder: (context) => [
              PopupMenuItem(
                enabled: false,
                child: Text(
                  'APPLY TAG',
                  style: TextStyle(
                    fontSize: 10,
                    fontWeight: FontWeight.bold,
                    color: palette.muted,
                  ),
                ),
              ),
              ...mailState.tags.map((t) {
                final hasTag = selectedMsg?.tagIds.contains(t.id) ?? false;
                return PopupMenuItem(
                  value: t.id,
                  child: Row(
                    children: [
                      Container(
                        width: 10,
                        height: 10,
                        decoration: BoxDecoration(
                          color: t.color,
                          shape: BoxShape.circle,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          t.name,
                          style: TextStyle(color: palette.text, fontSize: 12),
                        ),
                      ),
                      if (hasTag)
                        Icon(
                          Icons.check_rounded,
                          size: 16,
                          color: palette.accent,
                        ),
                    ],
                  ),
                );
              }),
            ],
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(8),
                color: palette.glassTint.withValues(alpha: 0.5),
                border: Border.all(color: palette.border.withValues(alpha: 0.5)),
              ),
              child: Row(
                children: [
                  Icon(
                    Icons.label_outline_rounded,
                    size: 15,
                    color: palette.text,
                  ),
                  const SizedBox(width: 6),
                  Text(
                    'Label',
                    style: TextStyle(
                      fontSize: 12,
                      color: palette.text,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: 'Rules',
            icon: Icon(
              Icons.rule_folder_outlined,
              size: 15,
              color: palette.text,
            ),
            onPressed: () {
              showDialog(
                context: context,
                barrierColor: Colors.black.withValues(alpha: 0.6),
                builder: (_) => const RulesDialog(),
              );
            },
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: 'Workflows',
            icon: Icon(
              Icons.account_tree_outlined,
              size: 15,
              color: palette.text,
            ),
            onPressed: () {
              showDialog(
                context: context,
                barrierColor: Colors.black.withValues(alpha: 0.6),
                builder: (_) => const WorkflowsDialog(),
              );
            },
          ),
          const SizedBox(width: 6),
          CelestialButton(
            label: 'Palette',
            icon: Icon(
              Icons.terminal_rounded,
              size: 15,
              color: palette.text,
            ),
            onPressed: () {
              showDialog(
                context: context,
                barrierColor: Colors.black.withValues(alpha: 0.6),
                builder: (_) => const CommandPaletteDialog(),
              );
            },
          ),
        ],
      ),
    );
  }
}
