import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/models/email_account.dart';
import '../../core/models/email_folder.dart';
import '../../core/rules/mail_rule.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/widgets/celestial_components.dart';
import '../accounts/account_setup_dialog.dart';
import '../navigation/navigation_provider.dart';
import 'mail_provider.dart';
import 'rules_dialog.dart';
import 'widgets/email_list_row.dart';

/// Main Inbox / Folder message list view:
/// - Breadcrumb navigation
/// - Folder heading, account description & unread count
/// - Rules & Automation shortcut
/// - Search and filtering controls (All / Unread, Threads, Filter)
/// - Category filtering chips
/// - Recent mail section with select-all & sort controls
/// - Structured table/list rows (adaptive wide table vs split-pane row)
class MessageListView extends ConsumerStatefulWidget {
  final bool showRulesHeaderButton;
  const MessageListView({super.key, this.showRulesHeaderButton = false});

  @override
  ConsumerState<MessageListView> createState() => _MessageListViewState();
}

class _MessageListViewState extends ConsumerState<MessageListView> {
  final Set<String> _selectedIds = {};

  Future<void> _promptTargetFolderAndAct({
    required bool isCopy,
    required List<String> ids,
    required MailState mailState,
  }) async {
    final allFolders = <EmailFolder>[
      for (final acc in mailState.accounts) ...acc.folders,
    ];
    if (allFolders.isEmpty) return;
    String selectedId = allFolders.first.id;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (ctx, setDialogState) => AlertDialog(
          title: Text(
            '${isCopy ? 'Copy' : 'Move'} ${ids.length} message(s)',
          ),
          content: DropdownButtonFormField<String>(
            initialValue: selectedId,
            decoration: const InputDecoration(
              labelText: 'Destination Folder',
              border: OutlineInputBorder(),
            ),
            items: [
              for (final acc in mailState.accounts)
                for (final f in acc.folders)
                  DropdownMenuItem(
                    value: f.id,
                    child: Text('${acc.displayName} → ${f.name}'),
                  ),
            ],
            onChanged: (v) {
              if (v != null) setDialogState(() => selectedId = v);
            },
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: Text(isCopy ? 'Copy' : 'Move'),
            ),
          ],
        ),
      ),
    );
    if (confirmed != true || !mounted) return;
    final notifier = ref.read(mailProvider.notifier);
    if (isCopy) {
      await notifier.copyMessagesBatch(ids, selectedId);
    } else {
      await notifier.moveMessagesBatch(ids, selectedId);
    }
    if (mounted) setState(() => _selectedIds.clear());
  }

  String _formatDateTime(DateTime dt, {required bool wide}) {
    final now = DateTime.now();
    final isToday =
        dt.year == now.year && dt.month == now.month && dt.day == now.day;
    final yesterday = now.subtract(const Duration(days: 1));
    final isYesterday =
        dt.year == yesterday.year &&
        dt.month == yesterday.month &&
        dt.day == yesterday.day;

    if (isToday) {
      return wide
          ? 'Today, ${DateFormat('h:mm a').format(dt)}'
          : DateFormat('h:mm a').format(dt);
    }
    if (isYesterday) {
      return wide
          ? 'Yesterday, ${DateFormat('h:mm a').format(dt)}'
          : 'Yesterday';
    }
    return wide
        ? DateFormat('MMM d, h:mm a').format(dt)
        : DateFormat('MMM d · h:mm a').format(dt);
  }

  String _sortLabel(MessageSort sort) {
    switch (sort) {
      case MessageSort.newest:
        return 'Newest first';
      case MessageSort.oldest:
        return 'Oldest first';
      case MessageSort.sender:
        return 'By Sender';
      case MessageSort.subject:
        return 'By Subject';
    }
  }

  String _accountDescription(MailState mailState, int unreadCount) {
    if (mailState.accounts.isEmpty) {
      return 'No account connected';
    }
    if (mailState.selectedAccountId != null) {
      final acc = mailState.accounts
          .where((a) => a.id == mailState.selectedAccountId)
          .firstOrNull;
      if (acc != null) {
        return '${acc.emailAddress} · $unreadCount unread';
      }
    }
    if (mailState.accounts.length == 1) {
      return '${mailState.accounts.first.emailAddress} · $unreadCount unread';
    }
    return 'All ${mailState.accounts.length} accounts · $unreadCount unread';
  }

  List<({String label, VoidCallback? onTap})> _buildBreadcrumbs(
    MailState mailState,
  ) {
    final crumbs = <({String label, VoidCallback? onTap})>[
      (
        label: 'Mail',
        onTap: () => ref.read(mailProvider.notifier).selectFolder('uf_inbox'),
      ),
    ];

    if (mailState.selectedAccountId != null && mailState.accounts.length > 1) {
      final acc = mailState.accounts
          .where((a) => a.id == mailState.selectedAccountId)
          .firstOrNull;
      if (acc != null) {
        crumbs.add((
          label: acc.emailAddress,
          onTap: () => ref.read(mailProvider.notifier).selectAccountScope(acc),
        ));
      }
    }

    if (mailState.isSearchResultsActive) {
      crumbs.add((label: 'Search results', onTap: null));
    } else if (mailState.selectedTagId != null) {
      final tag = mailState.tags
          .where((t) => t.id == mailState.selectedTagId)
          .firstOrNull;
      crumbs.add((label: tag?.name ?? 'Tag', onTap: null));
    } else {
      crumbs.add((
        label: mailState.currentFolderObject?.name ?? 'Inbox',
        onTap: null,
      ));
    }
    return crumbs;
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final themeSettings = ref.watch(themeSettingsProvider);
    final listColor = themeSettings.panelColor(
      palette,
      palette.surface,
      showWallpaperInArea: themeSettings.showInMessageList,
    );
    final mailState = ref.watch(mailProvider);
    final accountById = <String, EmailAccount>{
      for (final a in mailState.accounts) a.id: a,
    };
    final messages = mailState.filteredMessages;
    final selectedMsg = mailState.selectedMessage;
    final unreadCount = mailState.currentFolderUnreadCount;
    final totalCount = mailState.currentFolderTotalCount;

    final showCompactAccount = mailState.accounts.length > 1;
    final isDedicatedListMode =
        !mailState.isReadingPaneVisible ||
        mailState.readingPaneLayout == 'Hidden';

    return LayoutBuilder(
      builder: (context, constraints) {
        final isTableLayout =
            isDedicatedListMode && constraints.maxWidth >= 680;

        return Container(
          width: double.infinity,
          decoration: BoxDecoration(color: listColor),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // 1. Header: Breadcrumbs + Heading + Account Description + Unread + Rules Shortcut
              Container(
                padding: const EdgeInsets.fromLTRB(16, 10, 14, 10),
                decoration: BoxDecoration(
                  border: Border(
                    bottom: BorderSide(
                      color: palette.border.withValues(alpha: 0.7),
                      width: 1.0,
                    ),
                  ),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: CelestialBreadcrumbs(
                            items: _buildBreadcrumbs(mailState),
                          ),
                        ),
                        if (widget.showRulesHeaderButton)
                          Tooltip(
                            message: 'Open Rules & Automation',
                            child: InkWell(
                              borderRadius: BorderRadius.circular(7),
                              onTap: () => ref
                                  .read(navigationProvider.notifier)
                                  .setSection(NavSection.rules),
                              child: Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 8,
                                  vertical: 3.5,
                                ),
                                decoration: BoxDecoration(
                                  color: palette.soft,
                                  borderRadius: BorderRadius.circular(7),
                                  border: Border.all(
                                    color: palette.border,
                                    width: 0.8,
                                  ),
                                ),
                                child: Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Icon(
                                      Icons.auto_awesome_outlined,
                                      size: 13,
                                      color: palette.accent,
                                    ),
                                    const SizedBox(width: 5),
                                    Text(
                                      'Rules & Automation',
                                      style: TextStyle(
                                        color: palette.textSecondary,
                                        fontSize: 11,
                                        fontWeight: FontWeight.w500,
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                            ),
                          ),
                      ],
                    ),
                    const SizedBox(height: 6),
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            mailState.currentHeading,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontSize: 18,
                              fontWeight: FontWeight.w700,
                              color: palette.text,
                              letterSpacing: -0.3,
                            ),
                          ),
                        ),
                        if (unreadCount > 0) ...[
                          const SizedBox(width: 8),
                          Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 8,
                              vertical: 2,
                            ),
                            decoration: BoxDecoration(
                              color: palette.accent.withValues(alpha: 0.14),
                              borderRadius: BorderRadius.circular(10),
                            ),
                            child: Text(
                              '$unreadCount',
                              style: TextStyle(
                                fontSize: 11.5,
                                fontWeight: FontWeight.w700,
                                color: palette.accent,
                                fontFeatures: const [
                                  FontFeature.tabularFigures(),
                                ],
                              ),
                            ),
                          ),
                        ],
                      ],
                    ),
                    const SizedBox(height: 2),
                    Text(
                      _accountDescription(mailState, unreadCount),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: palette.muted, fontSize: 11.5),
                    ),
                  ],
                ),
              ),

              // 2. Search & Filtering Controls: [All | Unread] + Threads + Filter
              Padding(
                padding: const EdgeInsets.fromLTRB(14, 10, 14, 6),
                child: LayoutBuilder(
                  builder: (context, filterConstraints) {
                    return SingleChildScrollView(
                      scrollDirection: Axis.horizontal,
                      child: ConstrainedBox(
                        constraints: BoxConstraints(
                          minWidth: filterConstraints.maxWidth.isFinite
                              ? filterConstraints.maxWidth
                              : 0,
                        ),
                        child: Row(
                          mainAxisAlignment: MainAxisAlignment.spaceBetween,
                          children: [
                            Container(
                              padding: const EdgeInsets.all(2),
                              decoration: BoxDecoration(
                                color: palette.soft,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.border.withValues(alpha: 0.8),
                                ),
                              ),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  _FilterSegmentChip(
                                    label: 'All',
                                    isSelected:
                                        mailState.filter == MessageFilter.all,
                                    palette: palette,
                                    onTap: () => ref
                                        .read(mailProvider.notifier)
                                        .setMessageFilter(MessageFilter.all),
                                  ),
                                  _FilterSegmentChip(
                                    label: 'Unread',
                                    isSelected:
                                        mailState.filter ==
                                        MessageFilter.unread,
                                    palette: palette,
                                    onTap: () => ref
                                        .read(mailProvider.notifier)
                                        .setMessageFilter(MessageFilter.unread),
                                  ),
                                ],
                              ),
                            ),
                            const SizedBox(width: 8),
                            Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Tooltip(
                                  message: mailState.groupByThread
                                      ? 'Disable conversation threading'
                                      : 'Group messages by conversation thread',
                                  child: MouseRegion(
                                    cursor: SystemMouseCursors.click,
                                    child: GestureDetector(
                                      onTap: () => ref
                                          .read(mailProvider.notifier)
                                          .toggleThreadGrouping(),
                                      child: Container(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 8,
                                          vertical: 5,
                                        ),
                                        decoration: BoxDecoration(
                                          color: mailState.groupByThread
                                              ? palette.accent.withValues(
                                                  alpha: 0.14,
                                                )
                                              : Colors.transparent,
                                          borderRadius: BorderRadius.circular(
                                            7,
                                          ),
                                        ),
                                        child: Row(
                                          mainAxisSize: MainAxisSize.min,
                                          children: [
                                            Icon(
                                              Icons.forum_outlined,
                                              size: 14,
                                              color: mailState.groupByThread
                                                  ? palette.accent
                                                  : palette.muted,
                                            ),
                                            const SizedBox(width: 4),
                                            Text(
                                              'Threads',
                                              style: TextStyle(
                                                fontSize: 11.5,
                                                color: mailState.groupByThread
                                                    ? palette.accent
                                                    : palette.muted,
                                                fontWeight:
                                                    mailState.groupByThread
                                                    ? FontWeight.w600
                                                    : FontWeight.w500,
                                              ),
                                            ),
                                          ],
                                        ),
                                      ),
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 2),
                                Tooltip(
                                  message: 'Advanced search & filter',
                                  child: MouseRegion(
                                    cursor: SystemMouseCursors.click,
                                    child: GestureDetector(
                                      onTap: () => ref
                                          .read(mailProvider.notifier)
                                          .openAdvancedSearch(),
                                      child: Container(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 8,
                                          vertical: 5,
                                        ),
                                        decoration: BoxDecoration(
                                          borderRadius: BorderRadius.circular(
                                            7,
                                          ),
                                        ),
                                        child: Row(
                                          mainAxisSize: MainAxisSize.min,
                                          children: [
                                            Icon(
                                              Icons.filter_list_rounded,
                                              size: 14,
                                              color: palette.muted,
                                            ),
                                            const SizedBox(width: 4),
                                            Text(
                                              'Filter',
                                              style: TextStyle(
                                                fontSize: 11.5,
                                                color: palette.muted,
                                                fontWeight: FontWeight.w500,
                                              ),
                                            ),
                                          ],
                                        ),
                                      ),
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ],
                        ),
                      ),
                    );
                  },
                ),
              ),

              // 3. Category Filtering Chips
              CelestialCategoryChips(
                categories: [
                  (id: 'all', label: 'All'),
                  for (final c in mailState.availableCategories)
                    (id: c, label: formatCategoryLabel(c)),
                ],
                selectedId: mailState.selectedCategory,
                onSelected: (id) =>
                    ref.read(mailProvider.notifier).setCategoryFilter(id),
              ),

              const SizedBox(height: 6),

              // 4. Recent Mail Section Header: Select-all + RECENT MAIL + Sort
              Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 5,
                ),
                child: Row(
                  children: [
                    InkWell(
                      onTap: () {
                        setState(() {
                          if (_selectedIds.length == messages.length &&
                              messages.isNotEmpty) {
                            _selectedIds.clear();
                          } else {
                            _selectedIds
                              ..clear()
                              ..addAll(messages.map((m) => m.id));
                          }
                        });
                      },
                      child: Icon(
                        _selectedIds.isNotEmpty &&
                                _selectedIds.length == messages.length
                            ? Icons.check_box_rounded
                            : (_selectedIds.isNotEmpty
                                  ? Icons.indeterminate_check_box_rounded
                                  : Icons.check_box_outline_blank_rounded),
                        size: 16,
                        color: _selectedIds.isNotEmpty
                            ? palette.accent
                            : palette.muted,
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        _selectedIds.isNotEmpty
                            ? '${_selectedIds.length} SELECTED'
                            : (messages.isEmpty ? 'NO MAIL' : 'RECENT MAIL'),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 10.5,
                          fontWeight: FontWeight.w700,
                          letterSpacing: 1.0,
                          color: _selectedIds.isNotEmpty
                              ? palette.accent
                              : palette.muted,
                        ),
                      ),
                    ),
                    PopupMenuButton<MessageSort>(
                      tooltip: 'Sort order',
                      color: palette.content,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(10),
                        side: BorderSide(color: palette.border),
                      ),
                      onSelected: (sort) =>
                          ref.read(mailProvider.notifier).setMessageSort(sort),
                      itemBuilder: (context) => [
                        for (final entry in const [
                          (MessageSort.newest, 'Newest first'),
                          (MessageSort.oldest, 'Oldest first'),
                          (MessageSort.sender, 'By Sender'),
                          (MessageSort.subject, 'By Subject'),
                        ])
                          PopupMenuItem(
                            value: entry.$1,
                            child: Text(
                              entry.$2,
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 13,
                              ),
                            ),
                          ),
                      ],
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            _sortLabel(mailState.sort),
                            style: TextStyle(
                              fontSize: 11.5,
                              color: palette.muted,
                            ),
                          ),
                          const SizedBox(width: 3),
                          Icon(
                            Icons.arrow_downward_rounded,
                            size: 13,
                            color: palette.muted,
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),

              if (_selectedIds.isNotEmpty)
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 6,
                  ),
                  decoration: BoxDecoration(
                    color: palette.accent.withValues(alpha: 0.1),
                    border: Border(
                      top: BorderSide(color: palette.border),
                      bottom: BorderSide(color: palette.border),
                    ),
                  ),
                  child: Wrap(
                    spacing: 8,
                    runSpacing: 4,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      TextButton.icon(
                        onPressed: () => _promptTargetFolderAndAct(
                          isCopy: false,
                          ids: _selectedIds.toList(),
                          mailState: mailState,
                        ),
                        icon: const Icon(
                          Icons.drive_file_move_outlined,
                          size: 15,
                        ),
                        label: const Text(
                          'Move',
                          style: TextStyle(fontSize: 11.5),
                        ),
                      ),
                      TextButton.icon(
                        onPressed: () => _promptTargetFolderAndAct(
                          isCopy: true,
                          ids: _selectedIds.toList(),
                          mailState: mailState,
                        ),
                        icon: const Icon(Icons.copy_outlined, size: 15),
                        label: const Text(
                          'Copy',
                          style: TextStyle(fontSize: 11.5),
                        ),
                      ),
                      TextButton.icon(
                        onPressed: () async {
                          final summary = await ref
                              .read(rulesProvider.notifier)
                              .applyRules(
                                scope: 'selected',
                                messageIds: _selectedIds.toList(),
                              );
                          await ref
                              .read(mailProvider.notifier)
                              .loadPersistedData();
                          if (context.mounted) {
                            ScaffoldMessenger.of(context).showSnackBar(
                              SnackBar(
                                content: Text(
                                  'Rules applied: ${summary.matched} matched, ${summary.actionsApplied} actions.',
                                ),
                              ),
                            );
                          }
                        },
                        icon: const Icon(Icons.rule_rounded, size: 15),
                        label: const Text(
                          'Run Rules',
                          style: TextStyle(fontSize: 11.5),
                        ),
                      ),
                      TextButton(
                        onPressed: () => setState(() => _selectedIds.clear()),
                        child: const Text(
                          'Clear',
                          style: TextStyle(fontSize: 11.5),
                        ),
                      ),
                    ],
                  ),
                ),

              // Wide Table Column Headers (when reading pane is hidden / dedicated inbox view)
              if (isTableLayout && messages.isNotEmpty)
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 22,
                    vertical: 6,
                  ),
                  decoration: BoxDecoration(
                    color: palette.soft.withValues(alpha: 0.45),
                    border: Border(
                      top: BorderSide(color: palette.border, width: 0.8),
                      bottom: BorderSide(color: palette.border, width: 0.8),
                    ),
                  ),
                  child: Row(
                    children: [
                      const SizedBox(width: 56),
                      Expanded(
                        flex: 3,
                        child: Text(
                          'SENDER',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 0.9,
                          ),
                        ),
                      ),
                      const SizedBox(width: 14),
                      Expanded(
                        flex: 5,
                        child: Text(
                          'SUBJECT',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 0.9,
                          ),
                        ),
                      ),
                      const SizedBox(width: 12),
                      SizedBox(
                        width: 96,
                        child: Text(
                          'CATEGORY',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 0.9,
                          ),
                        ),
                      ),
                      const SizedBox(width: 60),
                      SizedBox(
                        width: 116,
                        child: Text(
                          'RECEIVED',
                          textAlign: TextAlign.right,
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 10,
                            fontWeight: FontWeight.w700,
                            letterSpacing: 0.9,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),

              const SizedBox(height: 2),

              // 5. Message List / Table Body
              Expanded(
                child: mailState.accounts.isEmpty
                    ? CelestialStateView(
                        icon: Icons.mail_outline_rounded,
                        title: 'No Connected Accounts',
                        subtitle:
                            'Connect an email account to send and receive real messages.',
                        actionLabel: 'Add Account',
                        actionIcon: Icons.add_rounded,
                        onAction: () {
                          showDialog(
                            context: context,
                            barrierColor: Colors.black.withValues(alpha: 0.65),
                            builder: (ctx) => const AccountSetupDialog(),
                          );
                        },
                      )
                    : messages.isEmpty
                    ? CelestialStateView(
                        icon: Icons.inbox_outlined,
                        title: 'No messages in this folder.',
                        subtitle: mailState.searchQuery.isNotEmpty
                            ? 'Try clearing your search or category filter.'
                            : 'Everything here is caught up.',
                      )
                    : ListView.builder(
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                        itemCount: messages.length,
                        itemBuilder: (context, index) {
                          final msg = messages[index];
                          final isSelected = selectedMsg?.id == msg.id;

                          return RepaintBoundary(
                            key: ValueKey(msg.id),
                            child: GestureDetector(
                            onSecondaryTapDown: (details) async {
                              final notifier = ref.read(mailProvider.notifier);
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
                                    value: 'reply',
                                    child: Text('Reply'),
                                  ),
                                  const PopupMenuItem(
                                    value: 'reply_all',
                                    child: Text('Reply all'),
                                  ),
                                  const PopupMenuItem(
                                    value: 'forward',
                                    child: Text('Forward'),
                                  ),
                                  PopupMenuItem(
                                    value: 'toggle_read',
                                    child: Text(
                                      msg.isRead
                                          ? 'Mark as unread'
                                          : 'Mark as read',
                                    ),
                                  ),
                                  PopupMenuItem(
                                    value: 'toggle_star',
                                    child: Text(
                                      msg.isStarred ? 'Unstar' : 'Star / Flag',
                                    ),
                                  ),
                                  const PopupMenuItem(
                                    value: 'archive',
                                    child: Text('Archive'),
                                  ),
                                  const PopupMenuItem(
                                    value: 'delete',
                                    child: Text('Delete'),
                                  ),
                                  const PopupMenuItem(
                                    value: 'rule',
                                    child: Text('Create rule from sender…'),
                                  ),
                                ],
                              );
                              if (action == null) return;
                              if (action == 'reply' || action == 'reply_all') {
                                final subj =
                                    msg.subject.toLowerCase().startsWith('re:')
                                    ? msg.subject
                                    : 'Re: ${msg.subject}';
                                notifier.setComposeOpen(
                                  true,
                                  prefill: ComposeDraftPrefill(
                                    accountId: msg.accountId,
                                    to: msg.senderAddress,
                                    cc: action == 'reply_all'
                                        ? msg.ccRecipients.join(', ')
                                        : '',
                                    subject: subj,
                                    bodyText:
                                        '\n\n> ${msg.bodyText.replaceAll('\n', '\n> ')}',
                                  ),
                                );
                              } else if (action == 'forward') {
                                final subj =
                                    msg.subject.toLowerCase().startsWith('fwd:')
                                    ? msg.subject
                                    : 'Fwd: ${msg.subject}';
                                notifier.setComposeOpen(
                                  true,
                                  prefill: ComposeDraftPrefill(
                                    accountId: msg.accountId,
                                    subject: subj,
                                    bodyText:
                                        '\n\n---------- Forwarded message ---------\n${msg.bodyText}',
                                  ),
                                );
                              } else if (action == 'toggle_read') {
                                await notifier.markAsRead(msg.id, !msg.isRead);
                              } else if (action == 'toggle_star') {
                                await notifier.toggleStar(msg.id);
                              } else if (action == 'archive') {
                                await notifier.archiveMessage(msg.id);
                              } else if (action == 'delete') {
                                await notifier.deleteMessage(msg.id);
                              } else if (action == 'rule' && context.mounted) {
                                showDialog(
                                  context: context,
                                  builder: (_) => RulesDialog(
                                    initialSender: msg.senderAddress,
                                    initialSubject: msg.subject,
                                    initialAccountId: msg.accountId,
                                    initialFolderId: msg.folderId,
                                    initialCategory: msg.category,
                                  ),
                                );
                              }
                            },
                            child: Draggable<List<String>>(
                              data: _selectedIds.contains(msg.id)
                                  ? _selectedIds.toList()
                                  : [msg.id],
                              feedback: Material(
                                color: Colors.transparent,
                                child: Container(
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 12,
                                    vertical: 8,
                                  ),
                                  decoration: BoxDecoration(
                                    color: palette.accent,
                                    borderRadius: BorderRadius.circular(8),
                                  ),
                                  child: Text(
                                    _selectedIds.contains(msg.id) &&
                                            _selectedIds.length > 1
                                        ? 'Moving ${_selectedIds.length} messages'
                                        : msg.subject,
                                    style: TextStyle(
                                      color: palette.actionText,
                                      fontSize: 12,
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                ),
                              ),
                              child: EmailListRow(
                                message: msg,
                                receivingAccount: accountById[msg.accountId],
                                showAccountIndicator: showCompactAccount,
                                dateTimeLabel: _formatDateTime(
                                  msg.timestamp,
                                  wide: isTableLayout,
                                ),
                                isSelected: isSelected,
                                isChecked: _selectedIds.contains(msg.id),
                                isTableLayout: isTableLayout,
                                previewMaxLines: mailState.previewMaxLines,
                                onToggleCheck: () {
                                  setState(() {
                                    if (_selectedIds.contains(msg.id)) {
                                      _selectedIds.remove(msg.id);
                                    } else {
                                      _selectedIds.add(msg.id);
                                    }
                                  });
                                },
                                onTap: () {
                                  if (isDedicatedListMode) {
                                    ref
                                        .read(mailProvider.notifier)
                                        .openFocusedReading(msg);
                                  } else {
                                    ref
                                        .read(mailProvider.notifier)
                                        .selectMessage(msg);
                                  }
                                },
                                onDoubleTap: () => ref
                                    .read(mailProvider.notifier)
                                    .openFocusedReading(msg),
                                onToggleStar: () => ref
                                    .read(mailProvider.notifier)
                                    .toggleStar(msg.id),
                              ),
                            ),
                            ),
                          );
                        },
                      ),
              ),

              // 6. Bottom Panel Footer
              Container(
                height: 32,
                padding: const EdgeInsets.symmetric(horizontal: 16),
                alignment: Alignment.centerLeft,
                decoration: BoxDecoration(
                  border: Border(
                    top: BorderSide(color: palette.border, width: 1.0),
                  ),
                ),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        '$totalCount messages · $unreadCount unread',
                        style: TextStyle(color: palette.muted, fontSize: 11),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    if (mailState.isSearchResultsActive)
                      MouseRegion(
                        cursor: SystemMouseCursors.click,
                        child: GestureDetector(
                          onTap: () => ref
                              .read(mailProvider.notifier)
                              .clearSearchResults(),
                          child: Text(
                            'Clear search',
                            style: TextStyle(
                              color: palette.accent,
                              fontSize: 11,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _FilterSegmentChip extends StatelessWidget {
  final String label;
  final bool isSelected;
  final CelestialThemePalette palette;
  final VoidCallback onTap;

  const _FilterSegmentChip({
    required this.label,
    required this.isSelected,
    required this.palette,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          decoration: BoxDecoration(
            color: isSelected ? palette.content : Colors.transparent,
            borderRadius: BorderRadius.circular(6),
            border: isSelected
                ? Border.all(
                    color: palette.border.withValues(alpha: 0.7),
                    width: 0.6,
                  )
                : null,
          ),
          child: Text(
            label,
            style: TextStyle(
              fontSize: 12,
              fontWeight: isSelected ? FontWeight.w600 : FontWeight.w500,
              color: isSelected ? palette.text : palette.muted,
            ),
          ),
        ),
      ),
    );
  }
}
