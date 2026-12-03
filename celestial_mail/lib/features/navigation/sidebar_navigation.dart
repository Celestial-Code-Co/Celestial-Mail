import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/models/email_account.dart';
import '../../core/models/email_folder.dart';
import '../../core/models/email_tag.dart';
import '../../core/models/sync_status.dart';
import '../mail/mail_provider.dart';
import '../accounts/add_account_dialog.dart';
import 'navigation_provider.dart';

/// Authentic Sidebar Navigation matching the CELESTIAL Mail 96-page design PDF:
/// - WORKSPACE header with collapse icon
/// - Global views (Unread, Starred, Important) and per-account folders
/// - ACCOUNTS section (expandable with online status dots, + Add account)
/// - TAGS section (Work, Design, Personal with diamond icons)
/// - PRODUCTIVITY section (Contacts, Calendar, Tasks)
/// - Bottom Settings with Appearance & Privacy links, and local sync status
class SidebarNavigation extends ConsumerStatefulWidget {
  const SidebarNavigation({super.key});

  @override
  ConsumerState<SidebarNavigation> createState() => _SidebarNavigationState();
}

class _SidebarNavigationState extends ConsumerState<SidebarNavigation> {
  final Set<String> _expandedAccounts = {};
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
          ElevatedButton(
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
            ElevatedButton(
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

  List<Widget> _buildFolderTree({
    required EmailAccount account,
    required MailState mailState,
    required NavigationState navState,
    required CelestialThemePalette palette,
    String? parentId,
    int depth = 0,
  }) {
    final query = _folderSearchQuery.trim().toLowerCase();
    if (query.isNotEmpty && depth == 0) {
      return account.folders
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

    final children = account.folders.where((f) {
      final pid = (f.parentId == null || f.parentId!.isEmpty)
          ? null
          : f.parentId;
      return pid == parentId;
    }).toList();

    final widgets = <Widget>[];
    for (final fld in children) {
      final hasChildren = account.folders.any((f) => f.parentId == fld.id);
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
          _buildFolderTree(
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
                  color: palette.accent.withValues(alpha: 0.16),
                  borderRadius: BorderRadius.circular(6),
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
                    value: 'sync',
                    child: Text('Sync account'),
                  ),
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
              if (action == 'sync') {
                ref
                    .read(mailProvider.notifier)
                    .triggerSendReceive(accountId: account.id);
              } else if (action == 'mark_all_read') {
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
                  const SizedBox(width: 14),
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

    if (!isExpanded) {
      return Container(
        width: 58,
        decoration: BoxDecoration(
          color: sidebarColor,
          border: Border(right: BorderSide(color: palette.border, width: 1.0)),
        ),
        child: Column(
          children: [
            Container(
              height: 38,
              alignment: Alignment.center,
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
            Expanded(
              child: SingleChildScrollView(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
                child: Column(
                  children: [
                    ...mailState.unifiedFolders.map((folder) {
                      final isSelected =
                          navState.currentSection == NavSection.mail &&
                          mailState.selectedFolderId == folder.id &&
                          mailState.selectedTagId == null &&
                          mailState.selectedAccountId == null;
                      return Tooltip(
                        message: folder.name,
                        child: _CompactIconTile(
                          icon: _getFolderIcon(folder.type),
                          isSelected: isSelected,
                          onTap: () {
                            ref
                                .read(navigationProvider.notifier)
                                .setSection(NavSection.mail);
                            ref
                                .read(mailProvider.notifier)
                                .selectFolder(folder.id);
                          },
                        ),
                      );
                    }),
                    const Divider(height: 16),
                    Tooltip(
                      message: 'Add account',
                      child: _CompactIconTile(
                        icon: Icons.person_add_alt_1_outlined,
                        isSelected: false,
                        onTap: () => _showAddAccountDialog(context),
                      ),
                    ),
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
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Tooltip(
                message: 'Settings',
                child: _CompactIconTile(
                  icon: Icons.settings_outlined,
                  isSelected: navState.currentSection == NavSection.settings,
                  onTap: () => ref
                      .read(navigationProvider.notifier)
                      .openSettings(tab: 'general'),
                ),
              ),
            ),
          ],
        ),
      );
    }

    return Container(
      width: 220,
      decoration: BoxDecoration(
        color: sidebarColor,
        border: Border(right: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: Column(
        children: [
          // 1. WORKSPACE Header Row
          Container(
            height: 38,
            padding: const EdgeInsets.symmetric(horizontal: 16),
            alignment: Alignment.centerLeft,
            child: Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                Text(
                  'WORKSPACE',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 1.2,
                  ),
                ),
                MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () =>
                        ref.read(navigationProvider.notifier).toggleSidebar(),
                    child: Tooltip(
                      message: 'Collapse sidebar',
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

          // 2. Scrollable Navigation Sections
          Expanded(
            child: SingleChildScrollView(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  // --- MAIL Section Header ---
                  _SidebarSectionLabel(label: 'MAIL', palette: palette),
                  const SizedBox(height: 2),

                  // Mail Folders List
                  ...mailState.unifiedFolders.map((folder) {
                    final isSelected =
                        navState.currentSection == NavSection.mail &&
                        mailState.selectedFolderId == folder.id &&
                        mailState.selectedTagId == null &&
                        mailState.selectedAccountId == null;

                    return _SidebarItemTile(
                      icon: _getFolderIcon(folder.type),
                      label: folder.name,
                      count: folder.unreadCount > 0
                          ? folder.unreadCount
                          : (folder.totalCount > 0 &&
                                    _showTotalCount(folder.type)
                                ? folder.totalCount
                                : null),
                      isSelected: isSelected,
                      onTap: () {
                        ref
                            .read(navigationProvider.notifier)
                            .setSection(NavSection.mail);
                        ref.read(mailProvider.notifier).selectFolder(folder.id);
                      },
                    );
                  }),

                  const SizedBox(height: 14),

                  // --- ACCOUNTS Section Header ---
                  _SidebarSectionLabel(label: 'ACCOUNTS', palette: palette),
                  const SizedBox(height: 4),
                  if (mailState.accounts.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 6),
                      child: TextField(
                        controller: _folderSearchCtrl,
                        onChanged: (v) =>
                            setState(() => _folderSearchQuery = v),
                        style: TextStyle(color: palette.text, fontSize: 11.5),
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
                            borderRadius: BorderRadius.circular(6),
                            borderSide: BorderSide(color: palette.border),
                          ),
                        ),
                      ),
                    ),

                  if (mailState.accounts.isEmpty)
                    Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 6,
                      ),
                      child: Text(
                        'No accounts connected',
                        style: TextStyle(
                          color: palette.muted,
                          fontSize: 11,
                          fontStyle: FontStyle.italic,
                        ),
                      ),
                    ),

                  ...mailState.accounts.map((acc) {
                    final isExpanded = _expandedAccounts.contains(acc.id);
                    return Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _AccountHeaderTile(
                          account: acc,
                          isExpanded: isExpanded,
                          onToggle: () {
                            setState(() {
                              if (isExpanded) {
                                _expandedAccounts.remove(acc.id);
                              } else {
                                _expandedAccounts.add(acc.id);
                              }
                            });
                          },
                        ),
                        if (isExpanded)
                          Padding(
                            padding: const EdgeInsets.only(left: 16, bottom: 6),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Padding(
                                  padding: const EdgeInsets.only(
                                    left: 8,
                                    bottom: 2,
                                  ),
                                  child: Text(
                                    '${acc.emailAddress} · ${acc.providerLabel}',
                                    style: TextStyle(
                                      color: palette.muted,
                                      fontSize: 10.5,
                                    ),
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                ),
                                if (acc.lastError != null &&
                                    acc.lastError!.isNotEmpty)
                                  Padding(
                                    padding: const EdgeInsets.only(
                                      left: 8,
                                      bottom: 4,
                                    ),
                                    child: Text(
                                      acc.syncState.label,
                                      style: const TextStyle(
                                        color: Colors.redAccent,
                                        fontSize: 10,
                                        fontWeight: FontWeight.w500,
                                      ),
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                    ),
                                  ),
                                ..._buildFolderTree(
                                  account: acc,
                                  mailState: mailState,
                                  navState: navState,
                                  palette: palette,
                                ),
                              ],
                            ),
                          ),
                      ],
                    );
                  }),

                  // + Add account
                  _AddAccountTile(
                    onTap: () {
                      _showAddAccountDialog(context);
                    },
                  ),

                  const SizedBox(height: 14),

                  // --- TAGS Section Header ---
                  _SidebarSectionLabel(label: 'TAGS', palette: palette),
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

                  const SizedBox(height: 14),

                  // --- PRODUCTIVITY Section Header ---
                  _SidebarSectionLabel(label: 'PRODUCTIVITY', palette: palette),
                  const SizedBox(height: 2),

                  _SidebarItemTile(
                    icon: Icons.contacts_outlined,
                    label: 'Contacts',
                    isSelected: navState.currentSection == NavSection.contacts,
                    onTap: () {
                      ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.contacts);
                    },
                  ),

                  _SidebarItemTile(
                    icon: Icons.calendar_today_outlined,
                    label: 'Calendar',
                    isSelected: navState.currentSection == NavSection.calendar,
                    onTap: () {
                      ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.calendar);
                    },
                  ),

                  _SidebarItemTile(
                    icon: Icons.check_circle_outline_rounded,
                    label: 'Tasks',
                    isSelected: navState.currentSection == NavSection.tasks,
                    onTap: () {
                      ref
                          .read(navigationProvider.notifier)
                          .setSection(NavSection.tasks);
                    },
                  ),
                ],
              ),
            ),
          ),

          // 3. Bottom Settings & Local Status Footer
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
            decoration: BoxDecoration(
              border: Border(
                top: BorderSide(color: palette.border, width: 1.0),
              ),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                // Settings Main Link
                MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () {
                      ref
                          .read(navigationProvider.notifier)
                          .openSettings(tab: 'general');
                    },
                    child: Row(
                      children: [
                        Icon(
                          Icons.settings_outlined,
                          size: 16,
                          color: navState.currentSection == NavSection.settings
                              ? palette.accent
                              : palette.muted,
                        ),
                        const SizedBox(width: 8),
                        Text(
                          'Settings',
                          style: TextStyle(
                            color:
                                navState.currentSection == NavSection.settings
                                ? palette.accent
                                : palette.text,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),

                const SizedBox(height: 6),

                // Sublinks: Appearance, Privacy & security
                Padding(
                  padding: const EdgeInsets.only(left: 24),
                  child: Wrap(
                    spacing: 12,
                    runSpacing: 4,
                    children: [
                      MouseRegion(
                        cursor: SystemMouseCursors.click,
                        child: GestureDetector(
                          onTap: () {
                            ref
                                .read(navigationProvider.notifier)
                                .openSettings(tab: 'appearance');
                          },
                          child: Text(
                            'Appearance',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                            ),
                          ),
                        ),
                      ),
                      MouseRegion(
                        cursor: SystemMouseCursors.click,
                        child: GestureDetector(
                          onTap: () {
                            ref
                                .read(navigationProvider.notifier)
                                .openSettings(tab: 'privacy');
                          },
                          child: Text(
                            'Privacy & security',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                ),

                const SizedBox(height: 10),

                // All changes saved locally status indicator
                Row(
                  children: [
                    Icon(
                      Icons.check_circle_rounded,
                      size: 13,
                      color: palette.muted,
                    ),
                    const SizedBox(width: 6),
                    Expanded(
                      child: Text(
                        'All changes saved locally',
                        style: TextStyle(color: palette.muted, fontSize: 10.5),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                  ],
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
      barrierColor: Colors.black.withValues(alpha: 0.65),
      builder: (ctx) => const AddAccountDialog(),
    );
  }

  bool _showTotalCount(FolderType type) {
    return type == FolderType.allMail ||
        type == FolderType.starred ||
        type == FolderType.important ||
        type == FolderType.drafts ||
        type == FolderType.scheduled;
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

class _SidebarSectionLabel extends StatelessWidget {
  final String label;
  final CelestialThemePalette palette;

  const _SidebarSectionLabel({required this.label, required this.palette});

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      child: Text(
        label,
        style: TextStyle(
          color: palette.muted,
          fontSize: 10.5,
          fontWeight: FontWeight.w700,
          letterSpacing: 1.1,
        ),
      ),
    );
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
        child: Container(
          height: 32,
          margin: const EdgeInsets.symmetric(vertical: 1),
          padding: const EdgeInsets.symmetric(horizontal: 10),
          decoration: BoxDecoration(
            color: bgColor,
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              Icon(widget.icon, size: 16, color: iconColor),
              const SizedBox(width: 10),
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
                        : FontWeight.w400,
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

class _AccountHeaderTile extends StatefulWidget {
  final EmailAccount account;
  final bool isExpanded;
  final VoidCallback onToggle;

  const _AccountHeaderTile({
    required this.account,
    required this.isExpanded,
    required this.onToggle,
  });

  @override
  State<_AccountHeaderTile> createState() => _AccountHeaderTileState();
}

class _AccountHeaderTileState extends State<_AccountHeaderTile> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onToggle,
        child: Container(
          height: 30,
          padding: const EdgeInsets.symmetric(horizontal: 6),
          decoration: BoxDecoration(
            color: _isHovered ? palette.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(6),
          ),
          child: Row(
            children: [
              Icon(
                widget.isExpanded
                    ? Icons.keyboard_arrow_down_rounded
                    : Icons.keyboard_arrow_right_rounded,
                size: 16,
                color: palette.muted,
              ),
              const SizedBox(width: 4),
              Expanded(
                child: Text(
                  widget.account.displayName,
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w500,
                  ),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              if (widget.account.unreadCount > 0) ...[
                Text(
                  '${widget.account.unreadCount}',
                  style: TextStyle(color: palette.muted, fontSize: 11),
                ),
                const SizedBox(width: 6),
              ],
              // Account Sync / Connection Status Dot
              Tooltip(
                message:
                    widget.account.lastError ?? widget.account.syncState.label,
                child: Container(
                  width: 7,
                  height: 7,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: _accountDotColor(widget.account.syncState, palette),
                  ),
                ),
              ),
              const SizedBox(width: 4),
            ],
          ),
        ),
      ),
    );
  }

  Color _accountDotColor(
    SyncConnectionState state,
    CelestialThemePalette palette,
  ) {
    switch (state) {
      case SyncConnectionState.upToDate:
        return palette.statusOnline;
      case SyncConnectionState.connecting:
      case SyncConnectionState.synchronizing:
      case SyncConnectionState.partiallySynchronized:
        return Colors.amber;
      case SyncConnectionState.authenticationRequired:
      case SyncConnectionState.synchronizationFailed:
        return Colors.redAccent;
      case SyncConnectionState.notConnected:
      case SyncConnectionState.offline:
      case SyncConnectionState.syncPaused:
      case SyncConnectionState.cancelled:
        return palette.muted;
    }
  }
}

class _AddAccountTile extends StatefulWidget {
  final VoidCallback onTap;

  const _AddAccountTile({required this.onTap});

  @override
  State<_AddAccountTile> createState() => _AddAccountTileState();
}

class _AddAccountTileState extends State<_AddAccountTile> {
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
          padding: const EdgeInsets.symmetric(horizontal: 10),
          decoration: BoxDecoration(
            color: _isHovered ? palette.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(6),
          ),
          child: Row(
            children: [
              Icon(Icons.add_rounded, size: 15, color: palette.muted),
              const SizedBox(width: 8),
              Text(
                'Add account',
                style: TextStyle(color: palette.muted, fontSize: 12),
              ),
            ],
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
              // Diamond tag indicator
              Transform.rotate(
                angle: 0.785398, // 45 deg to make diamond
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
