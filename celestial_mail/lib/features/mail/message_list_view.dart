import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/models/email_account.dart';
import '../../core/models/email_folder.dart';
import '../../core/models/email_message.dart';
import '../../core/rules/mail_rule.dart';
import '../../core/widgets/receiving_account_badge.dart';
import '../accounts/add_account_dialog.dart';
import 'mail_provider.dart';
import 'rules_dialog.dart';

/// Middle panel email message list matching the CELESTIAL Mail 96-page design PDF:
/// - Header: 'Unified Inbox 12'
/// - Filter bar: 'All messages ∨', 'Unread', and 'Filter'
/// - Section bar: '☐ TODAY' and 'Newest first ↓'
/// - Message cards with avatar initials, sender name, time, subject, trailing icons (attachment, star, important, unread dot)
/// - Bottom footer: '284 messages · 12 unread'
class MessageListView extends ConsumerStatefulWidget {
  const MessageListView({super.key});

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
            ElevatedButton(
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

  String _formatTime(DateTime dt) {
    final now = DateTime.now();
    if (dt.year == now.year && dt.month == now.month && dt.day == now.day) {
      return DateFormat('h:mm a').format(dt);
    } else if (now.difference(dt).inDays < 2) {
      return 'Yesterday';
    } else {
      return DateFormat('MMM d').format(dt);
    }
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

    final isSideSplit =
        mailState.isReadingPaneVisible &&
        mailState.readingPaneLayout == 'Right';
    final isBottomSplit =
        mailState.isReadingPaneVisible &&
        mailState.readingPaneLayout == 'Bottom';

    return Container(
      width: isSideSplit ? 380 : double.infinity,
      decoration: BoxDecoration(
        color: listColor,
        border: Border(
          right: isSideSplit
              ? BorderSide(color: palette.border, width: 1.0)
              : BorderSide.none,
          bottom: isBottomSplit
              ? BorderSide(color: palette.border, width: 1.0)
              : BorderSide.none,
        ),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // 1. Header: 'Unified Inbox 12'
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 14, 16, 8),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    mailState.currentHeading,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 20,
                      fontWeight: FontWeight.w700,
                      color: palette.text,
                      letterSpacing: -0.3,
                    ),
                  ),
                ),
                if (unreadCount > 0) ...[
                  const SizedBox(width: 8),
                  Text(
                    '$unreadCount',
                    style: TextStyle(
                      fontSize: 17,
                      fontWeight: FontWeight.w600,
                      color: palette.accent,
                    ),
                  ),
                ],
              ],
            ),
          ),

          // 2. Filter Tabs: 'All messages ∨', 'Unread', and 'Y Filter'
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
            child: Row(
              children: [
                // All messages dropdown tab
                Flexible(
                  child: PopupMenuButton<MessageFilter>(
                    tooltip: 'Filter messages',
                    color: palette.content,
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                      side: BorderSide(color: palette.border),
                    ),
                    onSelected: (filter) {
                      ref.read(mailProvider.notifier).setMessageFilter(filter);
                    },
                    itemBuilder: (context) => [
                      PopupMenuItem(
                        value: MessageFilter.all,
                        child: Text(
                          'All messages',
                          style: TextStyle(color: palette.text, fontSize: 13),
                        ),
                      ),
                      PopupMenuItem(
                        value: MessageFilter.unread,
                        child: Text(
                          'Unread only',
                          style: TextStyle(color: palette.text, fontSize: 13),
                        ),
                      ),
                    ],
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Flexible(
                          child: Text(
                            mailState.filter == MessageFilter.unread
                                ? 'Unread'
                                : 'All messages',
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontSize: 13,
                              fontWeight: FontWeight.w500,
                              color: palette.text,
                            ),
                          ),
                        ),
                        const SizedBox(width: 4),
                        Icon(
                          Icons.keyboard_arrow_down_rounded,
                          size: 16,
                          color: palette.muted,
                        ),
                      ],
                    ),
                  ),
                ),

                const SizedBox(width: 12),

                // Unread tab button
                MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () {
                      final newFilter = mailState.filter == MessageFilter.unread
                          ? MessageFilter.all
                          : MessageFilter.unread;
                      ref
                          .read(mailProvider.notifier)
                          .setMessageFilter(newFilter);
                    },
                    child: Text(
                      'Unread',
                      style: TextStyle(
                        fontSize: 13,
                        fontWeight: mailState.filter == MessageFilter.unread
                            ? FontWeight.w600
                            : FontWeight.w400,
                        color: mailState.filter == MessageFilter.unread
                            ? palette.accent
                            : palette.muted,
                      ),
                    ),
                  ),
                ),

                const Spacer(),

                // Filter icon button
                MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () {
                      ref.read(mailProvider.notifier).openAdvancedSearch();
                    },
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.filter_list_rounded,
                          size: 15,
                          color: palette.muted,
                        ),
                        const SizedBox(width: 4),
                        Text(
                          'Filter',
                          style: TextStyle(
                            fontSize: 12.5,
                            color: palette.muted,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),

          const SizedBox(height: 8),

          // 3. Sub-header section bar: '☐ TODAY' & 'Newest first ↓'
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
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
                Text(
                  _selectedIds.isNotEmpty
                      ? '${_selectedIds.length} SELECTED'
                      : 'TODAY',
                  style: TextStyle(
                    fontSize: 10.5,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 1.1,
                    color: _selectedIds.isNotEmpty
                        ? palette.accent
                        : palette.muted,
                  ),
                ),
                const Spacer(),
                PopupMenuButton<MessageSort>(
                  tooltip: 'Sort order',
                  color: palette.content,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                    side: BorderSide(color: palette.border),
                  ),
                  onSelected: (sort) {
                    ref.read(mailProvider.notifier).setMessageSort(sort);
                  },
                  itemBuilder: (context) => [
                    PopupMenuItem(
                      value: MessageSort.newest,
                      child: Text(
                        'Newest first',
                        style: TextStyle(color: palette.text, fontSize: 13),
                      ),
                    ),
                    PopupMenuItem(
                      value: MessageSort.oldest,
                      child: Text(
                        'Oldest first',
                        style: TextStyle(color: palette.text, fontSize: 13),
                      ),
                    ),
                    PopupMenuItem(
                      value: MessageSort.sender,
                      child: Text(
                        'By Sender',
                        style: TextStyle(color: palette.text, fontSize: 13),
                      ),
                    ),
                    PopupMenuItem(
                      value: MessageSort.subject,
                      child: Text(
                        'By Subject',
                        style: TextStyle(color: palette.text, fontSize: 13),
                      ),
                    ),
                  ],
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        _sortLabel(mailState.sort),
                        style: TextStyle(fontSize: 11.5, color: palette.muted),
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
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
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
                    icon: const Icon(Icons.drive_file_move_outlined, size: 15),
                    label: const Text('Move', style: TextStyle(fontSize: 11.5)),
                  ),
                  TextButton.icon(
                    onPressed: () => _promptTargetFolderAndAct(
                      isCopy: true,
                      ids: _selectedIds.toList(),
                      mailState: mailState,
                    ),
                    icon: const Icon(Icons.copy_outlined, size: 15),
                    label: const Text('Copy', style: TextStyle(fontSize: 11.5)),
                  ),
                  TextButton.icon(
                    onPressed: () async {
                      final summary = await ref
                          .read(rulesProvider.notifier)
                          .applyRules(
                            scope: 'selected',
                            messageIds: _selectedIds.toList(),
                          );
                      await ref.read(mailProvider.notifier).loadPersistedData();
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
                    child: const Text('Clear', style: TextStyle(fontSize: 11.5)),
                  ),
                ],
              ),
            ),

          const SizedBox(height: 2),

          // 4. Message Cards List
          Expanded(
            child: mailState.accounts.isEmpty
                ? Center(
                    child: Padding(
                      padding: const EdgeInsets.all(24.0),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Icon(
                            Icons.mail_outline_rounded,
                            size: 44,
                            color: palette.muted.withValues(alpha: 0.5),
                          ),
                          const SizedBox(height: 12),
                          Text(
                            'No Connected Accounts',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 16,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                          const SizedBox(height: 6),
                          Text(
                            'Connect an email account to send and receive real messages.',
                            textAlign: TextAlign.center,
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 12.5,
                            ),
                          ),
                          const SizedBox(height: 16),
                          ElevatedButton.icon(
                            onPressed: () {
                              showDialog(
                                context: context,
                                barrierColor: Colors.black.withValues(
                                  alpha: 0.65,
                                ),
                                builder: (ctx) => const AddAccountDialog(),
                              );
                            },
                            icon: const Icon(Icons.add_rounded, size: 16),
                            label: const Text('Add Account'),
                            style: ElevatedButton.styleFrom(
                              backgroundColor: palette.accent,
                              foregroundColor: palette.actionText,
                              shape: RoundedRectangleBorder(
                                borderRadius: BorderRadius.circular(8),
                              ),
                              padding: const EdgeInsets.symmetric(
                                horizontal: 16,
                                vertical: 10,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ),
                  )
                : messages.isEmpty
                ? Center(
                    child: Text(
                      'No messages in this folder.',
                      style: TextStyle(color: palette.muted, fontSize: 13),
                    ),
                  )
                : ListView.builder(
                    padding: const EdgeInsets.symmetric(horizontal: 8),
                    itemCount: messages.length,
                    itemBuilder: (context, index) {
                      final msg = messages[index];
                      final isSelected = selectedMsg?.id == msg.id;

                      return GestureDetector(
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
                              builder: (_) =>
                                  RulesDialog(initialSender: msg.senderAddress),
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
                          child: _EmailCardItem(
                            message: msg,
                            receivingAccount: accountById[msg.accountId],
                            timeStr: _formatTime(msg.timestamp),
                            isSelected: isSelected,
                            isChecked: _selectedIds.contains(msg.id),
                            onToggleCheck: () {
                              setState(() {
                                if (_selectedIds.contains(msg.id)) {
                                  _selectedIds.remove(msg.id);
                                } else {
                                  _selectedIds.add(msg.id);
                                }
                              });
                            },
                            previewMaxLines: mailState.previewMaxLines,
                            onTap: () {
                              ref.read(mailProvider.notifier).selectMessage(msg);
                            },
                            onToggleStar: () {
                              ref.read(mailProvider.notifier).toggleStar(msg.id);
                            },
                          ),
                        ),
                      );
                    },
                  ),
          ),

          // 5. Bottom Panel Footer: real database counts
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
                      onTap: () =>
                          ref.read(mailProvider.notifier).clearSearchResults(),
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
  }
}

class _EmailCardItem extends StatefulWidget {
  final EmailMessage message;
  final EmailAccount? receivingAccount;
  final String timeStr;
  final bool isSelected;
  final bool isChecked;
  final VoidCallback? onToggleCheck;
  final int previewMaxLines;
  final VoidCallback onTap;
  final VoidCallback onToggleStar;

  const _EmailCardItem({
    required this.message,
    this.receivingAccount,
    required this.timeStr,
    required this.isSelected,
    this.isChecked = false,
    this.onToggleCheck,
    this.previewMaxLines = 2,
    required this.onTap,
    required this.onToggleStar,
  });

  @override
  State<_EmailCardItem> createState() => _EmailCardItemState();
}

class _EmailCardItemState extends State<_EmailCardItem> {
  bool _isHovered = false;

  String _getInitials(String name) {
    final parts = name.trim().split(RegExp(r'\s+'));
    if (parts.isEmpty || parts[0].isEmpty) return 'U';
    if (parts.length == 1) return parts[0][0].toUpperCase();
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final msg = widget.message;

    Color bgColor = Colors.transparent;
    Border? border;

    if (widget.isSelected) {
      bgColor = palette.selectedCard;
      border = Border.all(color: palette.selectedCard, width: 1.0);
    } else if (_isHovered) {
      bgColor = palette.hover;
    }

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: Container(
          margin: const EdgeInsets.symmetric(vertical: 2),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          decoration: BoxDecoration(
            color: bgColor,
            borderRadius: BorderRadius.circular(10),
            border: border,
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // Sender Avatar Circle or selection checkbox on hover/checked
              if (widget.isChecked || _isHovered)
                GestureDetector(
                  onTap: widget.onToggleCheck,
                  child: Container(
                    width: 36,
                    height: 36,
                    alignment: Alignment.center,
                    child: Icon(
                      widget.isChecked
                          ? Icons.check_box_rounded
                          : Icons.check_box_outline_blank_rounded,
                      size: 18,
                      color: widget.isChecked ? palette.accent : palette.muted,
                    ),
                  ),
                )
              else
                Container(
                  width: 36,
                  height: 36,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: palette.selectedCard,
                  ),
                  alignment: Alignment.center,
                  child: Text(
                    _getInitials(msg.senderName),
                    style: TextStyle(
                      color: palette.isDark
                          ? const Color(0xFFBAC7FF)
                          : palette.accent,
                      fontSize: 12,
                      fontWeight: FontWeight.w700,
                    ),
                  ),
                ),

              const SizedBox(width: 10),

              // Message Details Column
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    // Row 1: Sender Name & Timestamp
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            msg.senderName,
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 13,
                              fontWeight: msg.isRead
                                  ? FontWeight.w500
                                  : FontWeight.w700,
                            ),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                        Text(
                          widget.timeStr,
                          style: TextStyle(color: palette.muted, fontSize: 11),
                        ),
                      ],
                    ),

                    const SizedBox(height: 2),

                    // Row 2: Subject & Trailing Status Icons
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            msg.subject,
                            style: TextStyle(
                              color: msg.isRead
                                  ? palette.textSecondary
                                  : palette.text,
                              fontSize: 12.5,
                              fontWeight: msg.isRead
                                  ? FontWeight.w400
                                  : FontWeight.w600,
                            ),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                        const SizedBox(width: 6),
                        Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            if (msg.attachments.isNotEmpty)
                              Padding(
                                padding: const EdgeInsets.only(right: 4),
                                child: Icon(
                                  Icons.attach_file_rounded,
                                  size: 14,
                                  color: palette.muted,
                                ),
                              ),
                            GestureDetector(
                              onTap: widget.onToggleStar,
                              child: Padding(
                                padding: const EdgeInsets.only(right: 4),
                                child: Icon(
                                  msg.isStarred
                                      ? Icons.star_rounded
                                      : Icons.star_border_rounded,
                                  size: 15,
                                  color: msg.isStarred
                                      ? const Color(0xFFFBBF24)
                                      : palette.muted,
                                ),
                              ),
                            ),
                            if (msg.isImportant)
                              Padding(
                                padding: const EdgeInsets.only(right: 4),
                                child: Icon(
                                  Icons.change_history_rounded,
                                  size: 13,
                                  color: palette.accent,
                                ),
                              ),
                            if (!msg.isRead)
                              Container(
                                width: 6,
                                height: 6,
                                decoration: BoxDecoration(
                                  shape: BoxShape.circle,
                                  color: palette.statusUnread,
                                ),
                              ),
                          ],
                        ),
                      ],
                    ),

                    if (widget.previewMaxLines > 0) ...[
                      const SizedBox(height: 3),

                      // Row 3: Snippet
                      Text(
                        msg.snippet,
                        style: TextStyle(color: palette.muted, fontSize: 11.5),
                        maxLines: widget.previewMaxLines,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ],
                    if (widget.receivingAccount != null &&
                        widget.receivingAccount!.isValid) ...[
                      const SizedBox(height: 5),
                      ReceivingAccountBadge(
                        account: widget.receivingAccount,
                        compact: true,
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
}
