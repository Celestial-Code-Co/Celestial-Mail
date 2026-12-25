import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/models/email_account.dart';
import '../../core/models/email_folder.dart';
import '../../core/models/email_tag.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/widgets/celestial_components.dart';
import '../accounts/account_setup_dialog.dart';
import '../mail/mail_provider.dart';
import '../mail/rules_dialog.dart';
import 'navigation_provider.dart';

/// Fixed Left Sidebar Navigation:
/// - Celestial Mail logo and branding + collapse button
/// - Primary 'New message' CTA
/// - Account selector with account name, email, and sync dot
/// - Primary folders: Inbox, Starred, Sent, Drafts, Archive, Trash
/// - Custom folders tree (with create, rename, move, delete, drag-drop)
/// - Tags
/// - Rules & Automation (Rules, Execution History)
/// - Workspace (Contacts, Calendar, Tasks)
/// - Footer: Privacy & Security info and Settings
class SidebarNavigation extends ConsumerStatefulWidget {
  final bool showRulesSection;
  final bool showPrivacyFooter;
  const SidebarNavigation({
    super.key,
    this.showRulesSection = false,
    this.showPrivacyFooter = false,
  });

  @override
  ConsumerState<SidebarNavigation> createState() => _SidebarNavigationState();
}

class _SidebarNavigationState extends ConsumerState<SidebarNavigation> {
  final Set<String> _collapsedFolders = {};
  final TextEditingController _folderSearchCtrl = TextEditingController();
  String _folderSearchQuery = '';

  @override
  void dispose() {
    _folderSearchCtrl.dispose();
    super.dispose();
  }

  Future<String?> _promptFolderName(String title, {String initial = ''}) async {
    final ctrl = TextEditingController(text: initial);
    final result = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text(title),
        content: TextField(
          controller: ctrl,
          autofocus: true,
          decoration: const InputDecoration(hintText: 'Folder name'),
          onSubmitted: (v) => Navigator.pop(ctx, v.trim()),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, ctrl.text.trim()),
            child: const Text('Save'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    return result;
  }

  Future<void> _promptMoveFolder(EmailAccount acc, EmailFolder folder) async {
    String? selectedParent = folder.parentId;
    final candidates = acc.folders.where((f) => f.id != folder.id).toList();
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setDialogState) => AlertDialog(
          title: Text('Move "${folder.name}"'),
          content: DropdownButtonFormField<String?>(
            initialValue: candidates.any((c) => c.id == selectedParent)
                ? selectedParent
                : null,
            decoration: const InputDecoration(
              labelText: 'Parent Folder',
              border: OutlineInputBorder(),
            ),
            items: [
              const DropdownMenuItem<String?>(
                value: null,
                child: Text('Top-level (Account Root)'),
              ),
              ...candidates.map(
                (c) =>
                    DropdownMenuItem<String?>(value: c.id, child: Text(c.name)),
              ),
            ],
            onChanged: (v) => setDialogState(() => selectedParent = v),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Move'),
            ),
          ],
        ),
      ),
    );
    if (confirmed == true && mounted) {
      try {
        await ref
            .read(mailProvider.notifier)
            .moveFolder(folder.id, newParentId: selectedParent);
      } catch (e) {
        if (mounted) {
          ScaffoldMessenger.of(
            context,
          ).showSnackBar(SnackBar(content: Text('Could not move folder: $e')));
        }
      }
    }
  }

  Future<void> _createCustomFolderForActiveAccount(MailState mailState) async {
    final targetAcc = mailState.selectedAccountId != null
        ? mailState.accounts
              .where((a) => a.id == mailState.selectedAccountId)
              .firstOrNull
        : (mailState.activeAccount.isValid
              ? mailState.activeAccount
              : mailState.accounts.firstOrNull);
    if (targetAcc == null) {
      _showAddAccountDialog(context);
      return;
    }
    final name = await _promptFolderName('New Custom Folder');
    if (name == null || name.isEmpty || !mounted) return;
    await ref
        .read(mailProvider.notifier)
        .createFolder(accountId: targetAcc.id, name: name);
  }

  List<Widget> _buildCustomFolderTree({
    required EmailAccount account,
    required MailState mailState,
    required NavigationState navState,
    required CelestialThemePalette palette,
    String? parentId,
    int depth = 0,
  }) {
    final customFolders = account.folders
        .where((f) => f.type == FolderType.custom)
        .toList();
    if (customFolders.isEmpty) return const [];

    final query = _folderSearchQuery.trim().toLowerCase();
    if (query.isNotEmpty && depth == 0) {
      return customFolders
          .where((f) => f.name.toLowerCase().contains(query))
          .map(
            (fld) => _buildFolderTile(
              account: account,
              fld: fld,
              hasChildren: false,
              depth: 0,
              mailState: mailState,
              navState: navState,
              palette: palette,
            ),
          )
          .toList();
    }

    final customIds = customFolders.map((f) => f.id).toSet();
    final children = customFolders.where((f) {
      final pid =
          (f.parentId == null ||
              f.parentId!.isEmpty ||
              !customIds.contains(f.parentId))
          ? null
          : f.parentId;
      return pid == parentId;
    }).toList();

    final widgets = <Widget>[];
    for (final fld in children) {
      final hasChildren = customFolders.any((f) => f.parentId == fld.id);
      final isCollapsed = _collapsedFolders.contains(fld.id);
      widgets.add(
        _buildFolderTile(
          account: account,
          fld: fld,
          hasChildren: hasChildren,
          depth: depth,
          mailState: mailState,
          navState: navState,
          palette: palette,
        ),
      );
      if (hasChildren && !isCollapsed) {
        widgets.addAll(
          _buildCustomFolderTree(
            account: account,
            mailState: mailState,
            navState: navState,
            palette: palette,
            parentId: fld.id,
            depth: depth + 1,
          ),
        );
      }
    }
    return widgets;
  }

  Widget _buildFolderTile({
    required EmailAccount account,
    required EmailFolder fld,
    required bool hasChildren,
    required int depth,
    required MailState mailState,
    required NavigationState navState,
    required CelestialThemePalette palette,
  }) {
    final isFldSelected =
        navState.currentSection == NavSection.mail &&
        mailState.selectedTagId == null &&
        mailState.selectedAccountId == account.id &&
        mailState.selectedFolderId == fld.id;
    final isCollapsed = _collapsedFolders.contains(fld.id);

    return DragTarget<List<String>>(
      onAcceptWithDetails: (details) async {
        await ref
            .read(mailProvider.notifier)
            .moveMessagesBatch(details.data, fld.id);
      },
      builder: (context, candidateData, rejectedData) {
        final isDragHover = candidateData.isNotEmpty;
        return Container(
          decoration: isDragHover
              ? BoxDecoration(
                  color: palette.accent.withValues(alpha: 0.14),
                  borderRadius: BorderRadius.circular(7),
                  border: Border.all(color: palette.accent),
                )
              : null,
          padding: EdgeInsets.only(left: depth * 12.0),
          child: GestureDetector(
            onSecondaryTapDown: (details) async {
              final action = await showMenu<String>(
                context: context,
                position: RelativeRect.fromLTRB(
                  details.globalPosition.dx,
                  details.globalPosition.dy,
                  details.globalPosition.dx,
                  details.globalPosition.dy,
                ),
                items: [
                  const PopupMenuItem(
                    value: 'mark_all_read',
                    child: Text('Mark folder as read'),
                  ),
                  const PopupMenuDivider(),
                  const PopupMenuItem(
                    value: 'new_folder',
                    child: Text('New folder…'),
                  ),
                  const PopupMenuItem(
                    value: 'new_subfolder',
                    child: Text('New subfolder…'),
                  ),
                  const PopupMenuItem(
                    value: 'rename',
                    child: Text('Rename folder…'),
                  ),
                  const PopupMenuItem(
                    value: 'move_folder',
                    child: Text('Move folder…'),
                  ),
                  PopupMenuItem(
                    value: 'toggle_favorite',
                    child: Text(
                      fld.isFavorite
                          ? 'Remove from favourites'
                          : 'Add to favourites',
                    ),
                  ),
                  if (fld.type == FolderType.custom)
                    const PopupMenuItem(
                      value: 'delete',
                      child: Text('Delete folder'),
                    ),
                ],
              );
              if (action == null) return;
              if (action == 'mark_all_read') {
                final folderMsgs = mailState.messages
                    .where(
                      (m) =>
                          m.accountId == account.id &&
                          m.folderId == fld.id &&
                          !m.isRead,
                    )
                    .toList();
                for (final m in folderMsgs) {
                  await ref.read(mailProvider.notifier).markAsRead(m.id, true);
                }
              } else if (action == 'new_folder' && context.mounted) {
                final name = await _promptFolderName('New Folder');
                if (name != null && name.isNotEmpty) {
                  await ref
                      .read(mailProvider.notifier)
                      .createFolder(accountId: account.id, name: name);
                }
              } else if (action == 'new_subfolder' && context.mounted) {
                final name = await _promptFolderName(
                  'New Subfolder in "${fld.name}"',
                );
                if (name != null && name.isNotEmpty) {
                  _collapsedFolders.remove(fld.id);
                  await ref
                      .read(mailProvider.notifier)
                      .createFolder(
                        accountId: account.id,
                        name: name,
                        parentId: fld.id,
                      );
                }
              } else if (action == 'rename' && context.mounted) {
                final name = await _promptFolderName(
                  'Rename Folder',
                  initial: fld.name,
                );
                if (name != null && name.isNotEmpty) {
                  await ref
                      .read(mailProvider.notifier)
                      .renameFolder(fld.id, name);
                }
              } else if (action == 'move_folder' && context.mounted) {
                await _promptMoveFolder(account, fld);
              } else if (action == 'toggle_favorite') {
                await ref
                    .read(mailProvider.notifier)
                    .setFolderFavorite(fld.id, !fld.isFavorite);
              } else if (action == 'delete' && context.mounted) {
                await ref.read(mailProvider.notifier).deleteFolder(fld.id);
              }
            },
            child: Row(
              children: [
                if (hasChildren)
                  InkWell(
                    onTap: () {
                      setState(() {
                        if (isCollapsed) {
                          _collapsedFolders.remove(fld.id);
                        } else {
                          _collapsedFolders.add(fld.id);
                        }
                      });
                    },
                    child: Icon(
                      isCollapsed
                          ? Icons.chevron_right_rounded
                          : Icons.expand_more_rounded,
                      size: 14,
                      color: palette.muted,
                    ),
                  )
                else
                  const SizedBox(width: 10),
                Expanded(
                  child: _SidebarItemTile(
                    icon: _getFolderIcon(fld.type),
                    label: fld.isFavorite ? '★ ${fld.name}' : fld.name,
                    count: fld.unreadCount > 0
                        ? fld.unreadCount
                        : (fld.totalCount > 0 ? fld.totalCount : null),
                    isSelected: isFldSelected,
                    onTap: () {
                      ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.mail);
                      ref
                          .read(mailProvider.notifier)
                          .selectAccountFolder(account.id, fld.id);
                    },
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  int? _primaryFolderCount(MailState mailState, EmailFolder folder) {
    final scopedAccountId = mailState.selectedAccountId;
    if (scopedAccountId != null) {
      final acc = mailState.accounts
          .where((a) => a.id == scopedAccountId)
          .firstOrNull;
      if (acc != null) {
        if (folder.type == FolderType.starred) {
          final c = mailState.messages
              .where((m) => m.accountId == acc.id && m.isStarred)
              .length;
          return c > 0 ? c : null;
        }
        final match = acc.folders
            .where((f) => f.type == folder.type)
            .firstOrNull;
        if (match != null) {
          if (folder.type == FolderType.drafts) {
            return match.totalCount > 0 ? match.totalCount : null;
          }
          return match.unreadCount > 0 ? match.unreadCount : null;
        }
      }
      return null;
    }

    if (folder.type == FolderType.drafts) {
      return folder.totalCount > 0 ? folder.totalCount : null;
    }
    return folder.unreadCount > 0
        ? folder.unreadCount
        : (folder.type == FolderType.starred && folder.totalCount > 0
              ? folder.totalCount
              : null);
  }

  void _selectPrimaryFolder(MailState mailState, EmailFolder folder) {
    ref.read(navigationProvider.notifier).setSection(NavSection.mail);
    final scopedAccountId = mailState.selectedAccountId;
    if (scopedAccountId != null) {
      final acc = mailState.accounts
          .where((a) => a.id == scopedAccountId)
          .firstOrNull;
      final match = acc?.folders
          .where((f) => f.type == folder.type)
          .firstOrNull;
      if (acc != null && match != null) {
        ref.read(mailProvider.notifier).selectAccountFolder(acc.id, match.id);
        return;
      }
      ref
          .read(mailProvider.notifier)
          .selectFolder(folder.id, preserveAccount: true);
      return;
    }
    ref.read(mailProvider.notifier).selectFolder(folder.id);
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final themeSettings = ref.watch(themeSettingsProvider);
    final sidebarColor = themeSettings.panelColor(
      palette,
      palette.surface,
      showWallpaperInArea: themeSettings.showInSidebar,
    );
    final mailState = ref.watch(mailProvider);
    final navState = ref.watch(navigationProvider);

    final isExpanded = navState.isSidebarExpanded;
    final screenWidth = MediaQuery.sizeOf(context).width;
    final expandedWidth = screenWidth >= 1680
        ? 252.0
        : (screenWidth >= 1360 ? 236.0 : 224.0);

    if (!isExpanded) {
      return _buildCollapsedSidebar(
        context,
        palette,
        sidebarColor,
        mailState,
        navState,
      );
    }

    final scopedAccounts = mailState.selectedAccountId != null
        ? mailState.accounts
              .where((a) => a.id == mailState.selectedAccountId)
              .toList()
        : mailState.accounts;
    final totalCustomFolders = scopedAccounts.fold<int>(
      0,
      (sum, acc) =>
          sum + acc.folders.where((f) => f.type == FolderType.custom).length,
    );

    return AnimatedContainer(
      duration: const Duration(milliseconds: 180),
      curve: Curves.easeOutCubic,
      width: expandedWidth,
      decoration: BoxDecoration(
        color: sidebarColor,
        border: Border(right: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: ClipRect(
        child: OverflowBox(
          alignment: Alignment.topLeft,
          minWidth: expandedWidth - 1.0,
          maxWidth: expandedWidth - 1.0,
          child: Column(
            children: [
              // 1. Compact Sidebar Controls Row (single logo & branding live in top header)
              Container(
                height: 40,
                padding: const EdgeInsets.symmetric(horizontal: 12),
                decoration: BoxDecoration(
                  border: Border(
                    bottom: BorderSide(color: palette.border, width: 1.0),
                  ),
                ),
                child: Row(
                  children: [
                    Text(
                      'MAILBOX',
                      style: TextStyle(
                        color: palette.muted,
                        fontSize: 10.5,
                        fontWeight: FontWeight.w700,
                        letterSpacing: 0.9,
                      ),
                    ),
                    const Spacer(),
                    Tooltip(
                      message: 'Collapse sidebar',
                      child: InkWell(
                        borderRadius: BorderRadius.circular(7),
                        onTap: () => ref
                            .read(navigationProvider.notifier)
                            .toggleSidebar(),
                        child: Container(
                          width: 28,
                          height: 28,
                          alignment: Alignment.center,
                          child: Icon(
                            Icons.menu_rounded,
                            size: 16,
                            color: palette.muted,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),

              // 2. Compose Button + Account Selector
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 12, 12, 8),
                child: Column(
                  children: [
                    MouseRegion(
                      cursor: SystemMouseCursors.click,
                      child: GestureDetector(
                        onTap: () {
                          ref
                              .read(navigationProvider.notifier)
                              .setSection(NavSection.mail);
                          ref.read(mailProvider.notifier).openCompose();
                        },
                        child: Container(
                          height: 36,
                          decoration: BoxDecoration(
                            color: palette.accent,
                            borderRadius: BorderRadius.circular(9),
                          ),
                          alignment: Alignment.center,
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Icon(
                                Icons.edit_outlined,
                                size: 15,
                                color: palette.actionText,
                              ),
                              const SizedBox(width: 7),
                              Text(
                                'New message',
                                style: TextStyle(
                                  color: palette.actionText,
                                  fontSize: 13,
                                  fontWeight: FontWeight.w600,
                                  letterSpacing: -0.1,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(height: 10),
                    CelestialAccountSelector(
                      accounts: mailState.accounts,
                      activeAccount: mailState.activeAccount,
                      selectedAccountId: mailState.selectedAccountId,
                      onSelectUnified: () {
                        ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.mail);
                        ref.read(mailProvider.notifier).selectUnifiedScope();
                      },
                      onSelectAccount: (acc) {
                        ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.mail);
                        ref.read(mailProvider.notifier).selectAccountScope(acc);
                      },
                      onAddAccount: () => _showAddAccountDialog(context),
                      onSyncAccount: (acc) => ref
                          .read(mailProvider.notifier)
                          .triggerSendReceive(accountId: acc.id),
                    ),
                  ],
                ),
              ),

              // 3. Scrollable Navigation Sections
              Expanded(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 10,
                    vertical: 4,
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const CelestialSectionHeader(label: 'MAILBOX'),
                      const SizedBox(height: 2),
                      ...mailState.unifiedFolders.map((folder) {
                        final isSelected =
                            navState.currentSection == NavSection.mail &&
                            mailState.selectedTagId == null &&
                            (mailState.selectedFolderId == folder.id ||
                                (mailState.currentFolderObject?.type ==
                                        folder.type &&
                                    folder.type != FolderType.custom));
                        return DragTarget<List<String>>(
                          onAcceptWithDetails: (details) async {
                            await ref
                                .read(mailProvider.notifier)
                                .moveMessagesBatch(details.data, folder.id);
                          },
                          builder: (context, candidateData, _) {
                            final isDragHover = candidateData.isNotEmpty;
                            return Container(
                              decoration: isDragHover
                                  ? BoxDecoration(
                                      color: palette.accent.withValues(
                                        alpha: 0.14,
                                      ),
                                      borderRadius: BorderRadius.circular(8),
                                      border: Border.all(color: palette.accent),
                                    )
                                  : null,
                              child: _SidebarItemTile(
                                icon: _getFolderIcon(folder.type),
                                label: folder.name,
                                count: _primaryFolderCount(mailState, folder),
                                isSelected: isSelected,
                                onTap: () =>
                                    _selectPrimaryFolder(mailState, folder),
                              ),
                            );
                          },
                        );
                      }),

                      const SizedBox(height: 14),

                      // Custom Folders
                      CelestialSectionHeader(
                        label: 'CUSTOM FOLDERS',
                        trailing: Tooltip(
                          message: 'New custom folder',
                          child: InkWell(
                            borderRadius: BorderRadius.circular(5),
                            onTap: () =>
                                _createCustomFolderForActiveAccount(mailState),
                            child: Padding(
                              padding: const EdgeInsets.all(2),
                              child: Icon(
                                Icons.add_rounded,
                                size: 15,
                                color: palette.muted,
                              ),
                            ),
                          ),
                        ),
                      ),
                      if (totalCustomFolders > 3)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 6),
                          child: TextField(
                            controller: _folderSearchCtrl,
                            onChanged: (v) =>
                                setState(() => _folderSearchQuery = v),
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 11.5,
                            ),
                            decoration: InputDecoration(
                              isDense: true,
                              contentPadding: const EdgeInsets.symmetric(
                                horizontal: 8,
                                vertical: 6,
                              ),
                              hintText: 'Search folders…',
                              hintStyle: TextStyle(
                                color: palette.muted,
                                fontSize: 11,
                              ),
                              prefixIcon: Icon(
                                Icons.search_rounded,
                                size: 14,
                                color: palette.muted,
                              ),
                              prefixIconConstraints: const BoxConstraints(
                                minWidth: 26,
                                minHeight: 24,
                              ),
                              border: OutlineInputBorder(
                                borderRadius: BorderRadius.circular(7),
                                borderSide: BorderSide(color: palette.border),
                              ),
                            ),
                          ),
                        ),
                      if (totalCustomFolders == 0)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 4,
                          ),
                          child: Text(
                            'No custom folders',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                        )
                      else
                        for (final acc in scopedAccounts)
                          ..._buildCustomFolderTree(
                            account: acc,
                            mailState: mailState,
                            navState: navState,
                            palette: palette,
                          ),

                      if (mailState.tags.isNotEmpty) ...[
                        const SizedBox(height: 14),
                        const CelestialSectionHeader(label: 'TAGS'),
                        const SizedBox(height: 2),
                        ...mailState.tags.map((tag) {
                          final isSelected =
                              navState.currentSection == NavSection.mail &&
                              mailState.selectedTagId == tag.id;
                          return _TagItemTile(
                            tag: tag,
                            isSelected: isSelected,
                            onTap: () {
                              ref
                                  .read(navigationProvider.notifier)
                                  .setSection(NavSection.mail);
                              ref.read(mailProvider.notifier).selectTag(tag.id);
                            },
                          );
                        }),
                      ],

                      if (widget.showRulesSection) ...[
                        const SizedBox(height: 14),

                        // Automation Section
                        const CelestialSectionHeader(
                          label: 'RULES & AUTOMATION',
                        ),
                        const SizedBox(height: 2),
                        _SidebarItemTile(
                          icon: Icons.rule_folder_outlined,
                          label: 'Rules',
                          isSelected: false,
                          onTap: () => showDialog<void>(
                            context: context,
                            barrierColor: Colors.black.withValues(alpha: 0.55),
                            builder: (_) => const RulesDialog(),
                          ),
                        ),
                        _SidebarItemTile(
                          icon: Icons.history_rounded,
                          label: 'Execution History',
                          isSelected:
                              navState.currentSection ==
                              NavSection.executionHistory,
                          onTap: () => ref
                              .read(navigationProvider.notifier)
                              .setSection(NavSection.executionHistory),
                        ),
                      ],

                      const SizedBox(height: 14),

                      // Productivity Section
                      const CelestialSectionHeader(label: 'WORKSPACE'),
                      const SizedBox(height: 2),
                      _SidebarItemTile(
                        icon: Icons.contacts_outlined,
                        label: 'Contacts',
                        isSelected:
                            navState.currentSection == NavSection.contacts,
                        onTap: () => ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.contacts),
                      ),
                      _SidebarItemTile(
                        icon: Icons.calendar_today_outlined,
                        label: 'Calendar',
                        isSelected:
                            navState.currentSection == NavSection.calendar,
                        onTap: () => ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.calendar),
                      ),
                      _SidebarItemTile(
                        icon: Icons.check_circle_outline_rounded,
                        label: 'Tasks',
                        isSelected: navState.currentSection == NavSection.tasks,
                        onTap: () => ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.tasks),
                      ),
                    ],
                  ),
                ),
              ),

              // 4. Bottom Footer: Settings & storage status (single consistent settings entry)
              Container(
                padding: const EdgeInsets.fromLTRB(10, 8, 10, 10),
                decoration: BoxDecoration(
                  border: Border(
                    top: BorderSide(color: palette.border, width: 1.0),
                  ),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    _SidebarItemTile(
                      icon: Icons.settings_outlined,
                      label: 'Settings',
                      isSelected:
                          navState.currentSection == NavSection.settings,
                      onTap: () => ref
                          .read(navigationProvider.notifier)
                          .openSettings(tab: 'general'),
                    ),
                    if (widget.showPrivacyFooter) ...[
                      const SizedBox(height: 8),
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 6),
                        child: Row(
                          children: [
                            Icon(
                              Icons.lock_outline_rounded,
                              size: 12,
                              color: palette.statusOnline,
                            ),
                            const SizedBox(width: 6),
                            Expanded(
                              child: Text(
                                mailState.blockRemoteImages
                                    ? 'Local-first · Images blocked'
                                    : 'Local-first · Saved locally',
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 10.5,
                                ),
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildCollapsedSidebar(
    BuildContext context,
    CelestialThemePalette palette,
    Color sidebarColor,
    MailState mailState,
    NavigationState navState,
  ) {
    return AnimatedContainer(
      duration: const Duration(milliseconds: 180),
      curve: Curves.easeOutCubic,
      width: 62,
      decoration: BoxDecoration(
        color: sidebarColor,
        border: Border(right: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: Column(
        children: [
          Container(
            height: 52,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              border: Border(
                bottom: BorderSide(color: palette.border, width: 1.0),
              ),
            ),
            child: IconButton(
              icon: Icon(
                Icons.menu_open_rounded,
                size: 18,
                color: palette.muted,
              ),
              tooltip: 'Expand sidebar',
              onPressed: () =>
                  ref.read(navigationProvider.notifier).toggleSidebar(),
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(10, 10, 10, 6),
            child: Tooltip(
              message: 'New message',
              child: MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: () {
                    ref
                        .read(navigationProvider.notifier)
                        .setSection(NavSection.mail);
                    ref.read(mailProvider.notifier).openCompose();
                  },
                  child: Container(
                    width: 40,
                    height: 36,
                    decoration: BoxDecoration(
                      color: palette.accent,
                      borderRadius: BorderRadius.circular(9),
                    ),
                    alignment: Alignment.center,
                    child: Icon(
                      Icons.edit_outlined,
                      size: 17,
                      color: palette.actionText,
                    ),
                  ),
                ),
              ),
            ),
          ),
          Expanded(
            child: SingleChildScrollView(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
              child: Column(
                children: [
                  ...mailState.unifiedFolders.map((folder) {
                    final isSelected =
                        navState.currentSection == NavSection.mail &&
                        mailState.selectedTagId == null &&
                        (mailState.selectedFolderId == folder.id ||
                            (mailState.currentFolderObject?.type ==
                                    folder.type &&
                                folder.type != FolderType.custom));
                    return Tooltip(
                      message: folder.name,
                      child: _CompactIconTile(
                        icon: _getFolderIcon(folder.type),
                        isSelected: isSelected,
                        onTap: () => _selectPrimaryFolder(mailState, folder),
                      ),
                    );
                  }),
                  if (widget.showRulesSection) ...[
                    const Divider(height: 16),
                    Tooltip(
                      message: 'Rules',
                      child: _CompactIconTile(
                        icon: Icons.rule_folder_outlined,
                        isSelected: false,
                        onTap: () => showDialog<void>(
                          context: context,
                          barrierColor: Colors.black.withValues(alpha: 0.55),
                          builder: (_) => const RulesDialog(),
                        ),
                      ),
                    ),
                    Tooltip(
                      message: 'Execution History',
                      child: _CompactIconTile(
                        icon: Icons.history_rounded,
                        isSelected:
                            navState.currentSection ==
                            NavSection.executionHistory,
                        onTap: () => ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.executionHistory),
                      ),
                    ),
                  ],
                  const Divider(height: 16),
                  Tooltip(
                    message: 'Contacts',
                    child: _CompactIconTile(
                      icon: Icons.contacts_outlined,
                      isSelected:
                          navState.currentSection == NavSection.contacts,
                      onTap: () => ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.contacts),
                    ),
                  ),
                  Tooltip(
                    message: 'Calendar',
                    child: _CompactIconTile(
                      icon: Icons.calendar_today_outlined,
                      isSelected:
                          navState.currentSection == NavSection.calendar,
                      onTap: () => ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.calendar),
                    ),
                  ),
                  Tooltip(
                    message: 'Tasks',
                    child: _CompactIconTile(
                      icon: Icons.check_circle_outline_rounded,
                      isSelected: navState.currentSection == NavSection.tasks,
                      onTap: () => ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.tasks),
                    ),
                  ),
                ],
              ),
            ),
          ),
          Container(
            padding: const EdgeInsets.symmetric(vertical: 8),
            decoration: BoxDecoration(
              border: Border(
                top: BorderSide(color: palette.border, width: 1.0),
              ),
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Tooltip(
                  message: 'Settings',
                  child: _CompactIconTile(
                    icon: Icons.settings_outlined,
                    isSelected:
                        navState.currentSection == NavSection.settings,
                    onTap: () => ref
                        .read(navigationProvider.notifier)
                        .openSettings(tab: 'general'),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  void _showAddAccountDialog(BuildContext context) {
    showDialog(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.55),
      builder: (ctx) => const AccountSetupDialog(),
    );
  }

  IconData _getFolderIcon(FolderType type) {
    switch (type) {
      case FolderType.inbox:
        return Icons.inbox_outlined;
      case FolderType.allMail:
        return Icons.mark_email_read_outlined;
      case FolderType.unread:
        return Icons.mail_outline_rounded;
      case FolderType.starred:
        return Icons.star_border_rounded;
      case FolderType.important:
        return Icons.warning_amber_rounded;
      case FolderType.sent:
        return Icons.send_outlined;
      case FolderType.drafts:
        return Icons.description_outlined;
      case FolderType.archive:
        return Icons.archive_outlined;
      case FolderType.scheduled:
        return Icons.access_time_rounded;
      case FolderType.trash:
        return Icons.delete_outline_rounded;
      case FolderType.spam:
        return Icons.shield_outlined;
      case FolderType.custom:
        return Icons.folder_outlined;
    }
  }
}

class _SidebarItemTile extends StatefulWidget {
  final IconData icon;
  final String label;
  final int? count;
  final bool isSelected;
  final VoidCallback onTap;

  const _SidebarItemTile({
    required this.icon,
    required this.label,
    this.count,
    required this.isSelected,
    required this.onTap,
  });

  @override
  State<_SidebarItemTile> createState() => _SidebarItemTileState();
}

class _SidebarItemTileState extends State<_SidebarItemTile> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    Color bgColor = Colors.transparent;
    Color textColor = palette.textSecondary;
    Color iconColor = palette.muted;

    if (widget.isSelected) {
      bgColor = palette.selectedNav;
      textColor = palette.isDark ? Colors.white : palette.accent;
      iconColor = palette.isDark ? Colors.white : palette.accent;
    } else if (_isHovered) {
      bgColor = palette.hover;
      textColor = palette.text;
      iconColor = palette.text;
    }

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          height: 31,
          margin: const EdgeInsets.symmetric(vertical: 1),
          padding: const EdgeInsets.symmetric(horizontal: 9),
          decoration: BoxDecoration(
            color: bgColor,
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              AnimatedContainer(
                duration: const Duration(milliseconds: 120),
                width: 2.5,
                height: widget.isSelected ? 14 : 0,
                margin: EdgeInsets.only(right: widget.isSelected ? 7 : 0),
                decoration: BoxDecoration(
                  color: widget.isSelected ? palette.accent : Colors.transparent,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
              Icon(widget.icon, size: 15.5, color: iconColor),
              const SizedBox(width: 9),
              Expanded(
                child: Text(
                  widget.label,
                  style: TextStyle(
                    color: textColor,
                    fontSize: 12.5,
                    fontWeight: widget.isSelected
                        ? FontWeight.w600
                        : FontWeight.w400,
                  ),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              if (widget.count != null)
                Text(
                  '${widget.count}',
                  style: TextStyle(
                    color: widget.isSelected
                        ? (palette.isDark
                              ? const Color(0xFFBAC7FF)
                              : palette.accent)
                        : palette.muted,
                    fontSize: 11.5,
                    fontWeight: widget.isSelected
                        ? FontWeight.w600
                        : FontWeight.w500,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _CompactIconTile extends StatefulWidget {
  final IconData icon;
  final bool isSelected;
  final VoidCallback onTap;

  const _CompactIconTile({
    required this.icon,
    required this.isSelected,
    required this.onTap,
  });

  @override
  State<_CompactIconTile> createState() => _CompactIconTileState();
}

class _CompactIconTileState extends State<_CompactIconTile> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: Container(
          width: 40,
          height: 34,
          margin: const EdgeInsets.symmetric(vertical: 2),
          decoration: BoxDecoration(
            color: widget.isSelected
                ? palette.selectedNav
                : (_isHovered ? palette.hover : Colors.transparent),
            borderRadius: BorderRadius.circular(8),
          ),
          alignment: Alignment.center,
          child: Icon(
            widget.icon,
            size: 17,
            color: widget.isSelected
                ? (palette.isDark ? Colors.white : palette.accent)
                : (_isHovered ? palette.text : palette.muted),
          ),
        ),
      ),
    );
  }
}

class _TagItemTile extends StatefulWidget {
  final EmailTag tag;
  final bool isSelected;
  final VoidCallback onTap;

  const _TagItemTile({
    required this.tag,
    required this.isSelected,
    required this.onTap,
  });

  @override
  State<_TagItemTile> createState() => _TagItemTileState();
}

class _TagItemTileState extends State<_TagItemTile> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: Container(
          height: 30,
          margin: const EdgeInsets.symmetric(vertical: 1),
          padding: const EdgeInsets.symmetric(horizontal: 10),
          decoration: BoxDecoration(
            color: widget.isSelected
                ? palette.selectedNav
                : (_isHovered ? palette.hover : Colors.transparent),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              Transform.rotate(
                angle: 0.785398,
                child: Container(
                  width: 8,
                  height: 8,
                  decoration: BoxDecoration(
                    color: widget.tag.color,
                    borderRadius: BorderRadius.circular(1.5),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  widget.tag.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: widget.isSelected
                        ? (palette.isDark ? Colors.white : palette.accent)
                        : palette.textSecondary,
                    fontSize: 12.5,
                    fontWeight: widget.isSelected
                        ? FontWeight.w600
                        : FontWeight.w400,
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
