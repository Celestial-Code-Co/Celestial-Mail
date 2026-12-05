import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_html/flutter_html.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';
import 'package:pasteboard/pasteboard.dart';

import '../../core/html/html_sanitizer.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/models/email_account.dart';
import '../../core/models/email_message.dart';
import '../../core/models/email_tag.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/widgets/receiving_account_badge.dart';
import '../accounts/add_account_dialog.dart';
import 'mail_provider.dart';

/// Right panel Reading Pane preserving the approved layout:
/// - Action bar: Archive, Delete, Tag, Reply, More options
/// - Tag pills, Subject, Sender details, Privacy banner, Message body, Attachments, Inline reply
class ReadingPaneView extends ConsumerStatefulWidget {
  const ReadingPaneView({super.key});

  @override
  ConsumerState<ReadingPaneView> createState() => _ReadingPaneViewState();
}

class _ReadingPaneViewState extends ConsumerState<ReadingPaneView> {
  bool _isInlineReplyOpen = false;
  bool _isReplyAll = false;
  bool _isSendingReply = false;
  String _imagePolicy = 'ask'; // 'always' | 'ask' | 'never'
  Set<String> _imageAllowList = {};
  final TextEditingController _replyController = TextEditingController();

  @override
  void initState() {
    super.initState();
    _loadImagePolicySettings();
  }

  Future<void> _loadImagePolicySettings() async {
    try {
      final s = await ref.read(mailRepositoryProvider).getSettings();
      if (!mounted) return;
      final policy =
          s['remote_image_policy'] ??
          (s['block_remote_images'] == 'false' ? 'always' : 'ask');
      Set<String> allowed = {};
      final rawList = s['remote_image_allowlist'];
      if (rawList != null && rawList.trim().isNotEmpty) {
        try {
          allowed = (jsonDecode(rawList) as List<dynamic>)
              .map((e) => e.toString().toLowerCase())
              .toSet();
        } catch (_) {}
      }
      setState(() {
        _imagePolicy = policy;
        _imageAllowList = allowed;
      });
    } catch (_) {}
  }

  Future<void> _allowSenderImages(String senderEmail) async {
    final normalized = senderEmail.trim().toLowerCase();
    if (normalized.isEmpty) return;
    final updated = Set<String>.from(_imageAllowList)..add(normalized);
    setState(() => _imageAllowList = updated);
    await ref
        .read(mailRepositoryProvider)
        .setSetting('remote_image_allowlist', jsonEncode(updated.toList()));
  }

  Future<void> _saveAttachmentAs(EmailAttachment att) async {
    final srcPath = att.localPath;
    if (srcPath == null || srcPath.isEmpty || !await File(srcPath).exists()) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Attachment "${att.fileName}" is not downloaded yet.',
            ),
          ),
        );
      }
      return;
    }
    final targetDir = await ref.read(mailRepositoryProvider).pickLocalFile();
    final destDir = targetDir != null
        ? File(targetDir).parent.path
        : '${Platform.environment['USERPROFILE'] ?? Directory.current.path}\\Downloads';
    final destPath = '$destDir${Platform.pathSeparator}${att.fileName}';
    await File(srcPath).copy(destPath);
    if (mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Saved to $destPath')));
    }
  }

  Future<void> _saveAllAttachments(List<EmailAttachment> atts) async {
    final baseDir =
        '${Platform.environment['USERPROFILE'] ?? Directory.current.path}\\Downloads\\CelestialAttachments';
    await Directory(baseDir).create(recursive: true);
    int saved = 0;
    for (final att in atts) {
      final p = att.localPath;
      if (p != null && p.isNotEmpty && await File(p).exists()) {
        await File(p).copy('$baseDir${Platform.pathSeparator}${att.fileName}');
        saved++;
      }
    }
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Saved $saved attachment(s) to $baseDir')),
      );
    }
  }

  Future<void> _copyAttachmentToClipboard(EmailAttachment att) async {
    final p = att.localPath;
    if (p == null || p.isEmpty || !await File(p).exists()) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Attachment "${att.fileName}" is not downloaded yet.',
            ),
          ),
        );
      }
      return;
    }
    await Pasteboard.writeFiles([p]);
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Copied "${att.fileName}" to clipboard')),
      );
    }
  }

  @override
  void dispose() {
    _replyController.dispose();
    super.dispose();
  }

  String _getInitials(String name) {
    final parts = name
        .trim()
        .split(RegExp(r'\s+'))
        .where((p) => p.isNotEmpty)
        .toList();
    if (parts.isEmpty) return 'U';
    if (parts.length == 1) return parts[0][0].toUpperCase();
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  Future<void> _sendInlineReply(
    EmailMessage msg,
    EmailAccount sendingAccount,
  ) async {
    if (_isSendingReply) return;
    final replyBody = _replyController.text.trim();
    if (replyBody.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Please enter a reply message before sending.'),
        ),
      );
      return;
    }

    if (!sendingAccount.isValid) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('No connected sending account available.'),
        ),
      );
      return;
    }

    final replySubject = msg.subject.toLowerCase().startsWith('re:')
        ? msg.subject
        : 'Re: ${msg.subject}';

    final toList = <String>[
      if (msg.senderAddress.isNotEmpty) msg.senderAddress,
    ];
    if (toList.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Cannot reply: sender email address is missing.'),
        ),
      );
      return;
    }

    final ccList = _isReplyAll
        ? [
            ...msg.toRecipients.where(
              (a) =>
                  a.toLowerCase() !=
                      sendingAccount.emailAddress.toLowerCase() &&
                  a.toLowerCase() != msg.senderAddress.toLowerCase(),
            ),
            ...msg.ccRecipients.where(
              (a) =>
                  a.toLowerCase() != sendingAccount.emailAddress.toLowerCase(),
            ),
          ]
        : const <String>[];

    setState(() => _isSendingReply = true);
    final undoSeconds = ref.read(mailProvider).undoSendSeconds;
    if (undoSeconds > 0) {
      final messenger = ScaffoldMessenger.of(context);
      messenger.hideCurrentSnackBar();
      messenger.showSnackBar(
        SnackBar(
          content: Text('Sending reply in $undoSeconds seconds…'),
          duration: Duration(seconds: undoSeconds),
          action: SnackBarAction(
            label: 'Undo',
            onPressed: () =>
                ref.read(mailProvider.notifier).cancelPendingSend(),
          ),
        ),
      );
    }

    try {
      await ref
          .read(mailProvider.notifier)
          .sendEmail(
            fromAccountId: sendingAccount.id,
            to: toList,
            cc: ccList,
            subject: replySubject,
            bodyText:
                '$replyBody\n\nOn ${DateFormat('EEE, MMM d, y h:mm a').format(msg.timestamp)}, ${msg.senderName} <${msg.senderAddress}> wrote:\n> ${msg.bodyText.replaceAll('\n', '\n> ')}',
            closeComposeOnSuccess: false,
            honorUndoSendDelay: true,
          );

      if (mounted) {
        setState(() {
          _isInlineReplyOpen = false;
          _isReplyAll = false;
          _isSendingReply = false;
        });
        _replyController.clear();
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Reply sent via SMTP and saved to Sent folder.'),
            backgroundColor: Color(0xFF1E3A8A),
            duration: Duration(seconds: 3),
          ),
        );
      }
    } on SendCancelledException {
      if (mounted) {
        setState(() => _isSendingReply = false);
        ScaffoldMessenger.of(context).hideCurrentSnackBar();
      }
    } catch (e) {
      if (mounted) {
        setState(() => _isSendingReply = false);
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Failed to send reply: ${e.toString().replaceFirst('Exception: ', '')}\nYour reply draft has been preserved.',
            ),
            backgroundColor: const Color(0xFF991B1B),
            duration: const Duration(seconds: 6),
          ),
        );
      }
    }
  }

  void _openDraftInCompose(EmailMessage msg) {
    ref
        .read(mailProvider.notifier)
        .openCompose(
          prefill: ComposeDraftPrefill(
            draftId: msg.id,
            accountId: msg.accountId,
            to: msg.toRecipients.join(', '),
            cc: msg.ccRecipients.join(', '),
            subject: msg.subject == '(No subject)' ? '' : msg.subject,
            bodyText: msg.bodyText,
          ),
        );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final themeSettings = ref.watch(themeSettingsProvider);
    final paneColor = themeSettings.panelColor(
      palette,
      palette.content,
      showWallpaperInArea: themeSettings.showInReadingPane,
    );
    final mailState = ref.watch(mailProvider);
    final msg = mailState.selectedMessage;

    if (mailState.accounts.isEmpty) {
      return Container(
        color: paneColor,
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                Icons.mail_lock_outlined,
                size: 48,
                color: palette.muted.withValues(alpha: 0.45),
              ),
              const SizedBox(height: 14),
              Text(
                'Welcome to CELESTIAL Mail',
                style: TextStyle(
                  fontSize: 20,
                  fontWeight: FontWeight.w600,
                  color: palette.text,
                ),
              ),
              const SizedBox(height: 6),
              Text(
                'Connect a real IMAP, POP3, or SMTP account to start syncing and sending email.',
                style: TextStyle(fontSize: 13, color: palette.muted),
              ),
              const SizedBox(height: 18),
              ElevatedButton.icon(
                onPressed: () {
                  showDialog(
                    context: context,
                    barrierColor: Colors.black.withValues(alpha: 0.65),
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
                    horizontal: 18,
                    vertical: 11,
                  ),
                ),
              ),
            ],
          ),
        ),
      );
    }

    if (msg == null) {
      return Container(
        color: paneColor,
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                Icons.mark_email_read_outlined,
                size: 48,
                color: palette.muted.withValues(alpha: 0.4),
              ),
              const SizedBox(height: 12),
              Text(
                'No message selected',
                style: TextStyle(
                  fontSize: 18,
                  fontWeight: FontWeight.w600,
                  color: palette.text,
                ),
              ),
              const SizedBox(height: 4),
              Text(
                'Choose a message from the list to preview it.',
                style: TextStyle(fontSize: 12, color: palette.muted),
              ),
            ],
          ),
        ),
      );
    }

    final msgAccount = mailState.accounts.firstWhere(
      (a) => a.id == msg.accountId,
      orElse: () => mailState.activeAccount,
    );
    final recipientSummary = msg.toRecipients.isNotEmpty
        ? msg.toRecipients.join(', ')
        : 'me';
    final dateStr = DateFormat('EEE, MMM d, y').format(msg.timestamp);
    final timeStr = DateFormat('h:mm a').format(msg.timestamp);

    return Container(
      color: paneColor,
      child: Column(
        children: [
          // 1. Reading Pane Top Action Bar
          Container(
            height: 48,
            padding: const EdgeInsets.symmetric(horizontal: 20),
            decoration: BoxDecoration(
              border: Border(
                bottom: BorderSide(color: palette.border, width: 1.0),
              ),
            ),
            child: Row(
              children: [
                // Left Actions: Archive, Delete, Tag
                _PaneActionButton(
                  icon: Icons.archive_outlined,
                  label: 'Archive',
                  onTap: () {
                    ref.read(mailProvider.notifier).archiveMessage(msg.id);
                  },
                ),
                const SizedBox(width: 8),
                _PaneActionButton(
                  icon: Icons.delete_outline_rounded,
                  label: 'Delete',
                  onTap: () {
                    ref.read(mailProvider.notifier).deleteMessage(msg.id);
                  },
                ),
                const SizedBox(width: 8),
                PopupMenuButton<String>(
                  tooltip: 'Apply tag',
                  color: palette.content,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                    side: BorderSide(color: palette.border),
                  ),
                  onSelected: (tagId) {
                    ref.read(mailProvider.notifier).toggleTag(msg.id, tagId);
                  },
                  itemBuilder: (context) {
                    if (mailState.tags.isEmpty) {
                      return [
                        PopupMenuItem<String>(
                          enabled: false,
                          child: Text(
                            'No tags created yet',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 12,
                            ),
                          ),
                        ),
                      ];
                    }
                    return mailState.tags.map((t) {
                      final hasTag = msg.tagIds.contains(t.id);
                      return PopupMenuItem<String>(
                        value: t.id,
                        child: Row(
                          children: [
                            Container(
                              width: 8,
                              height: 8,
                              decoration: BoxDecoration(
                                color: t.color,
                                shape: BoxShape.circle,
                              ),
                            ),
                            const SizedBox(width: 8),
                            Expanded(
                              child: Text(
                                t.name,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 12.5,
                                ),
                              ),
                            ),
                            if (hasTag)
                              Icon(
                                Icons.check_rounded,
                                size: 15,
                                color: palette.accent,
                              ),
                          ],
                        ),
                      );
                    }).toList();
                  },
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 6,
                    ),
                    decoration: BoxDecoration(
                      borderRadius: BorderRadius.circular(6),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.label_outline_rounded,
                          size: 16,
                          color: palette.muted,
                        ),
                        const SizedBox(width: 6),
                        Text(
                          'Tag',
                          style: TextStyle(
                            color: palette.textSecondary,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),

                const Spacer(),

                // Right Actions: Edit draft (for drafts), Reply, More options
                if (msg.isDraft ||
                    msg.folderId.toLowerCase().contains('draft')) ...[
                  _PaneActionButton(
                    icon: Icons.edit_outlined,
                    label: 'Edit draft',
                    onTap: () => _openDraftInCompose(msg),
                  ),
                  const SizedBox(width: 8),
                ],
                _PaneActionButton(
                  icon: mailState.defaultReplyBehavior == 'Reply all'
                      ? Icons.reply_all_rounded
                      : Icons.reply_rounded,
                  label: mailState.defaultReplyBehavior == 'Reply all'
                      ? 'Reply all'
                      : 'Reply',
                  onTap: () {
                    setState(() {
                      _isReplyAll =
                          mailState.defaultReplyBehavior == 'Reply all';
                      _isInlineReplyOpen = true;
                    });
                  },
                ),
                const SizedBox(width: 8),
                PopupMenuButton<String>(
                  tooltip: 'More actions',
                  color: palette.content,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                    side: BorderSide(color: palette.border),
                  ),
                  onSelected: (action) {
                    final notifier = ref.read(mailProvider.notifier);
                    switch (action) {
                      case 'mark_unread':
                        notifier.markAsRead(msg.id, false);
                        break;
                      case 'toggle_important':
                        notifier.toggleImportant(msg.id);
                        break;
                      case 'move_spam':
                        notifier.moveMessage(msg.id, 'uf_spam');
                        break;
                    }
                  },
                  itemBuilder: (context) => [
                    PopupMenuItem<String>(
                      value: 'mark_unread',
                      child: Text(
                        'Mark as unread',
                        style: TextStyle(color: palette.text, fontSize: 12.5),
                      ),
                    ),
                    PopupMenuItem<String>(
                      value: 'toggle_important',
                      child: Text(
                        msg.isImportant
                            ? 'Remove important'
                            : 'Mark as important',
                        style: TextStyle(color: palette.text, fontSize: 12.5),
                      ),
                    ),
                    PopupMenuItem<String>(
                      value: 'move_spam',
                      child: Text(
                        'Report spam',
                        style: TextStyle(color: palette.text, fontSize: 12.5),
                      ),
                    ),
                  ],
                  child: Container(
                    width: 32,
                    height: 32,
                    alignment: Alignment.center,
                    child: Icon(
                      Icons.more_horiz_rounded,
                      size: 18,
                      color: palette.muted,
                    ),
                  ),
                ),
              ],
            ),
          ),

          // 2. Email Content Area (Scrollable)
          Expanded(
            child: SingleChildScrollView(
              padding: const EdgeInsets.fromLTRB(28, 22, 28, 24),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  // Tag Badges Row
                  if (msg.tagIds.isNotEmpty) ...[
                    Row(
                      children: msg.tagIds.map((tagId) {
                        final tag = mailState.tags.firstWhere(
                          (t) => t.id == tagId,
                          orElse: () => EmailTag(
                            id: tagId,
                            name: tagId,
                            color: const Color(0xFF3B82F6),
                          ),
                        );

                        Color pillBg = palette.isDark
                            ? tag.color.withOpacity(0.18)
                            : tag.color.withOpacity(0.12);
                        Color pillBorder = tag.color.withOpacity(0.4);

                        return Container(
                          margin: const EdgeInsets.only(right: 8),
                          padding: const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 3,
                          ),
                          decoration: BoxDecoration(
                            color: pillBg,
                            borderRadius: BorderRadius.circular(6),
                            border: Border.all(color: pillBorder, width: 0.8),
                          ),
                          child: Text(
                            tag.name,
                            style: TextStyle(
                              color: tag.color,
                              fontSize: 11.5,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        );
                      }).toList(),
                    ),
                    const SizedBox(height: 12),
                  ],

                  // Subject Header (Large 24px bold)
                  Text(
                    msg.subject,
                    style: TextStyle(
                      fontSize: 23,
                      fontWeight: FontWeight.w700,
                      color: palette.text,
                      letterSpacing: -0.3,
                    ),
                  ),

                  const SizedBox(height: 16),

                  // Sender Details Row
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.center,
                    children: [
                      // Avatar circle (42px)
                      Container(
                        width: 42,
                        height: 42,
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
                            fontSize: 14,
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                      ),

                      const SizedBox(width: 14),

                      // Sender name & recipients info
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            RichText(
                              text: TextSpan(
                                children: [
                                  TextSpan(
                                    text: msg.senderName,
                                    style: TextStyle(
                                      color: palette.text,
                                      fontSize: 14,
                                      fontWeight: FontWeight.w700,
                                    ),
                                  ),
                                  TextSpan(
                                    text: ' <${msg.senderAddress}>',
                                    style: TextStyle(
                                      color: palette.muted,
                                      fontSize: 13,
                                      fontWeight: FontWeight.w400,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                            const SizedBox(height: 2),
                            Row(
                              children: [
                                Flexible(
                                  child: Text(
                                    'to $recipientSummary',
                                    style: TextStyle(
                                      color: palette.muted,
                                      fontSize: 12,
                                    ),
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                ),
                                const SizedBox(width: 3),
                                Icon(
                                  Icons.keyboard_arrow_down_rounded,
                                  size: 14,
                                  color: palette.muted,
                                ),
                              ],
                            ),
                            if (msgAccount.isValid) ...[
                              const SizedBox(height: 6),
                              ReceivingAccountBadge(
                                account: msgAccount,
                                showPrefix: true,
                              ),
                            ],
                          ],
                        ),
                      ),

                      // Date & Time
                      Column(
                        crossAxisAlignment: CrossAxisAlignment.end,
                        children: [
                          Text(
                            dateStr,
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                          const SizedBox(height: 2),
                          Text(
                            timeStr,
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),

                  if (msg.hasExternalImages &&
                      _imagePolicy != 'always' &&
                      !_imageAllowList.contains(
                        msg.senderAddress.trim().toLowerCase(),
                      ) &&
                      mailState.blockRemoteImages) ...[
                    const SizedBox(height: 20),

                    // Privacy & Security Banner (shown only when remote images are present & policy blocks them)
                    Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 14,
                        vertical: 10,
                      ),
                      decoration: BoxDecoration(
                        color: palette.banner,
                        borderRadius: BorderRadius.circular(8),
                        border: Border.all(
                          color: palette.bannerBorder,
                          width: 1.0,
                        ),
                      ),
                      child: Row(
                        children: [
                          Icon(
                            Icons.verified_user_outlined,
                            size: 16,
                            color: palette.accent,
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: Text(
                              mailState.loadExternalImages
                                  ? 'Remote images allowed for this message.'
                                  : 'Remote images are blocked to protect your privacy.',
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 12.5,
                                fontWeight: FontWeight.w500,
                              ),
                            ),
                          ),
                          if (!mailState.loadExternalImages &&
                              _imagePolicy != 'never') ...[
                            TextButton(
                              onPressed: () => ref
                                  .read(mailProvider.notifier)
                                  .toggleExternalImages(),
                              child: const Text(
                                'Download images',
                                style: TextStyle(
                                  fontSize: 12,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ),
                            if (msg.senderAddress.trim().isNotEmpty)
                              TextButton(
                                onPressed: () =>
                                    _allowSenderImages(msg.senderAddress),
                                child: const Text(
                                  'Always allow sender',
                                  style: TextStyle(fontSize: 12),
                                ),
                              ),
                          ],
                        ],
                      ),
                    ),
                  ],

                  const SizedBox(height: 24),

                  // Message Body (Sanitized HTML or Plain Text) with right-click context menu
                  GestureDetector(
                    onSecondaryTapDown: (details) async {
                      final action = await showMenu<String>(
                        context: context,
                        position: RelativeRect.fromLTRB(
                          details.globalPosition.dx,
                          details.globalPosition.dy,
                          details.globalPosition.dx,
                          details.globalPosition.dy,
                        ),
                        items: const [
                          PopupMenuItem(
                            value: 'copy',
                            child: Text('Copy message text'),
                          ),
                          PopupMenuItem(
                            value: 'reply',
                            child: Text('Reply with quote'),
                          ),
                        ],
                      );
                      if (action == 'copy') {
                        await Clipboard.setData(
                          ClipboardData(text: msg.bodyText),
                        );
                      } else if (action == 'reply') {
                        setState(() {
                          _isInlineReplyOpen = true;
                          _isReplyAll = false;
                        });
                      }
                    },
                    child:
                        (msg.bodyHtml != null &&
                            msg.bodyHtml!.trim().isNotEmpty)
                        ? Html(
                            data: HtmlSanitizer.sanitize(
                              msg.bodyHtml!,
                              blockRemoteImages:
                                  msg.hasExternalImages &&
                                  _imagePolicy != 'always' &&
                                  !_imageAllowList.contains(
                                    msg.senderAddress.trim().toLowerCase(),
                                  ) &&
                                  mailState.blockRemoteImages &&
                                  !mailState.loadExternalImages,
                              blockTracking: mailState.blockTracking,
                            ),
                            style: {
                              'body': Style(
                                color: palette.textSecondary,
                                fontSize: FontSize(13.5),
                                lineHeight: const LineHeight(1.6),
                                margin: Margins.zero,
                              ),
                            },
                          )
                        : SelectableText(
                            msg.bodyText,
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 13.5,
                              height: 1.65,
                              fontFamily: 'Segoe UI',
                            ),
                          ),
                  ),

                  const SizedBox(height: 32),

                  // Attachments Section (Matching Page 2)
                  if (msg.attachments.isNotEmpty) ...[
                    Row(
                      children: [
                        Text(
                          '${msg.attachments.length} attachments · ${_formatTotalSize(msg.attachments)}',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 12,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                        const Spacer(),
                        TextButton.icon(
                          onPressed: () => _saveAllAttachments(msg.attachments),
                          icon: const Icon(Icons.download_rounded, size: 15),
                          label: const Text(
                            'Save all',
                            style: TextStyle(fontSize: 12),
                          ),
                        ),
                      ],
                    ),
                    const SizedBox(height: 10),
                    Wrap(
                      spacing: 12,
                      runSpacing: 10,
                      children: msg.attachments.map((att) {
                        return _AttachmentCard(
                          attachment: att,
                          onSaveAs: () => _saveAttachmentAs(att),
                          onCopyFile: () => _copyAttachmentToClipboard(att),
                        );
                      }).toList(),
                    ),
                    const SizedBox(height: 28),
                  ],

                  // Inline Reply Composer
                  if (_isInlineReplyOpen) ...[
                    _InlineReplyComposer(
                      senderLabel:
                          '${msgAccount.displayName} · ${msgAccount.emailAddress}',
                      recipientName: msg.senderName,
                      recipientEmail: msg.senderAddress,
                      controller: _replyController,
                      isSending: _isSendingReply,
                      onSend: () => _sendInlineReply(msg, msgAccount),
                      onDiscard: () {
                        setState(() {
                          _isInlineReplyOpen = false;
                          _isReplyAll = false;
                        });
                        _replyController.clear();
                      },
                    ),
                  ] else if (msg.isDraft ||
                      msg.folderId.toLowerCase().contains('draft')) ...[
                    Row(
                      children: [
                        _QuickReplyButton(
                          icon: Icons.edit_outlined,
                          label: 'Continue editing draft',
                          onTap: () => _openDraftInCompose(msg),
                        ),
                      ],
                    ),
                  ] else ...[
                    // Bottom Quick Reply Bar (Reply, Reply all, Forward)
                    Row(
                      children: [
                        _QuickReplyButton(
                          icon: Icons.reply_rounded,
                          label: 'Reply',
                          onTap: () {
                            setState(() {
                              _isReplyAll = false;
                              _isInlineReplyOpen = true;
                            });
                          },
                        ),
                        const SizedBox(width: 10),
                        _QuickReplyButton(
                          icon: Icons.reply_all_rounded,
                          label: 'Reply all',
                          onTap: () {
                            setState(() {
                              _isReplyAll = true;
                              _isInlineReplyOpen = true;
                            });
                          },
                        ),
                        const SizedBox(width: 10),
                        _QuickReplyButton(
                          icon: Icons.forward_rounded,
                          label: 'Forward',
                          onTap: () {
                            ref
                                .read(mailProvider.notifier)
                                .openCompose(
                                  prefill: ComposeDraftPrefill(
                                    accountId: msg.accountId,
                                    subject:
                                        msg.subject.toLowerCase().startsWith(
                                          'fwd:',
                                        )
                                        ? msg.subject
                                        : 'Fwd: ${msg.subject}',
                                    bodyText:
                                        '\n\n---------- Forwarded message ---------\n'
                                        'From: ${msg.senderName} <${msg.senderAddress}>\n'
                                        'Date: $dateStr $timeStr\n'
                                        'Subject: ${msg.subject}\n\n'
                                        '${msg.bodyText}',
                                  ),
                                );
                          },
                        ),
                      ],
                    ),
                  ],
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  String _formatTotalSize(List<EmailAttachment> atts) {
    int total = 0;
    for (final a in atts) {
      total += a.fileSizeBytes;
    }
    if (total > 1024 * 1024) {
      return '${(total / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(total / 1024).toStringAsFixed(0)} KB';
  }
}

class _PaneActionButton extends StatefulWidget {
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  const _PaneActionButton({
    required this.icon,
    required this.label,
    required this.onTap,
  });

  @override
  State<_PaneActionButton> createState() => _PaneActionButtonState();
}

class _PaneActionButtonState extends State<_PaneActionButton> {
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
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(
            color: _isHovered ? palette.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(6),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                widget.icon,
                size: 16,
                color: _isHovered ? palette.text : palette.muted,
              ),
              const SizedBox(width: 6),
              Text(
                widget.label,
                style: TextStyle(
                  color: _isHovered ? palette.text : palette.textSecondary,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _PaneIconOnlyButton extends StatefulWidget {
  final IconData icon;
  final String tooltip;
  final VoidCallback onTap;

  const _PaneIconOnlyButton({
    required this.icon,
    required this.tooltip,
    required this.onTap,
  });

  @override
  State<_PaneIconOnlyButton> createState() => _PaneIconOnlyButtonState();
}

class _PaneIconOnlyButtonState extends State<_PaneIconOnlyButton> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return Tooltip(
      message: widget.tooltip,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => setState(() => _isHovered = true),
        onExit: (_) => setState(() => _isHovered = false),
        child: GestureDetector(
          onTap: widget.onTap,
          child: Container(
            width: 32,
            height: 32,
            decoration: BoxDecoration(
              color: _isHovered ? palette.hover : Colors.transparent,
              borderRadius: BorderRadius.circular(6),
            ),
            alignment: Alignment.center,
            child: Icon(
              widget.icon,
              size: 18,
              color: _isHovered ? palette.text : palette.muted,
            ),
          ),
        ),
      ),
    );
  }
}

class _AttachmentCard extends StatefulWidget {
  final EmailAttachment attachment;
  final VoidCallback? onSaveAs;
  final VoidCallback? onCopyFile;

  const _AttachmentCard({
    required this.attachment,
    this.onSaveAs,
    this.onCopyFile,
  });

  @override
  State<_AttachmentCard> createState() => _AttachmentCardState();
}

class _AttachmentCardState extends State<_AttachmentCard> {
  bool _isHovered = false;

  Future<void> _handleAttachmentTap(
    BuildContext context,
    EmailAttachment att,
  ) async {
    final path = att.localPath;
    if (path != null && path.isNotEmpty && await File(path).exists()) {
      final opened = await NativeMailService.instance.openLocalFile(path);
      if (!opened && context.mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open ${att.fileName}')),
        );
      }
      return;
    }
    if (context.mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            'Attachment "${att.fileName}" has not been downloaded to disk yet. Re-sync folder to fetch it.',
          ),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final att = widget.attachment;
    final isZip = att.fileName.toLowerCase().endsWith('.zip');
    final isAvailable = att.localPath != null && att.localPath!.isNotEmpty;

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: () => _handleAttachmentTap(context, att),
        onSecondaryTapDown: (details) async {
          final action = await showMenu<String>(
            context: context,
            position: RelativeRect.fromLTRB(
              details.globalPosition.dx,
              details.globalPosition.dy,
              details.globalPosition.dx,
              details.globalPosition.dy,
            ),
            items: const [
              PopupMenuItem(value: 'open', child: Text('Open')),
              PopupMenuItem(value: 'save', child: Text('Save as…')),
              PopupMenuItem(
                value: 'copy',
                child: Text('Copy file to clipboard'),
              ),
            ],
          );
          if (action == 'open' && context.mounted) {
            await _handleAttachmentTap(context, att);
          } else if (action == 'save') {
            widget.onSaveAs?.call();
          } else if (action == 'copy') {
            widget.onCopyFile?.call();
          }
        },
        child: Tooltip(
          message: isAvailable
              ? 'Open ${att.fileName}'
              : 'Not yet saved locally',
          child: Container(
            width: 260,
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: palette.attachment,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(
                color: _isHovered
                    ? palette.accent.withValues(alpha: 0.5)
                    : palette.attachmentBorder,
                width: 1.0,
              ),
            ),
            child: Row(
              children: [
                Container(
                  width: 38,
                  height: 38,
                  decoration: BoxDecoration(
                    color: palette.selectedCard,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  alignment: Alignment.center,
                  child: Icon(
                    isZip
                        ? Icons.folder_zip_outlined
                        : Icons.description_outlined,
                    size: 20,
                    color: palette.accent,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        att.fileName,
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 13,
                          fontWeight: FontWeight.w600,
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                      const SizedBox(height: 2),
                      Text(
                        isAvailable
                            ? '${att.formattedSize} · Saved'
                            : att.formattedSize,
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                    ],
                  ),
                ),
                Icon(
                  isAvailable
                      ? Icons.open_in_new_rounded
                      : Icons.download_outlined,
                  size: 15,
                  color: palette.muted,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _QuickReplyButton extends StatefulWidget {
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  const _QuickReplyButton({
    required this.icon,
    required this.label,
    required this.onTap,
  });

  @override
  State<_QuickReplyButton> createState() => _QuickReplyButtonState();
}

class _QuickReplyButtonState extends State<_QuickReplyButton> {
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
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
          decoration: BoxDecoration(
            color: _isHovered ? palette.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border, width: 1.0),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(widget.icon, size: 16, color: palette.muted),
              const SizedBox(width: 8),
              Text(
                widget.label,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Interactive Inline Reply Composer matching Page 10 of the design PDF
class _InlineReplyComposer extends StatelessWidget {
  final String senderLabel;
  final String recipientName;
  final String recipientEmail;
  final TextEditingController controller;
  final bool isSending;
  final VoidCallback onSend;
  final VoidCallback onDiscard;

  const _InlineReplyComposer({
    required this.senderLabel,
    required this.recipientName,
    required this.recipientEmail,
    required this.controller,
    this.isSending = false,
    required this.onSend,
    required this.onDiscard,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Header info: From & To
          Text(
            'From $senderLabel',
            style: TextStyle(color: palette.muted, fontSize: 12),
          ),
          const SizedBox(height: 4),
          Text(
            'To $recipientName <$recipientEmail>',
            style: TextStyle(
              color: palette.text,
              fontSize: 13,
              fontWeight: FontWeight.w500,
            ),
          ),
          const SizedBox(height: 12),

          // Message Input Field
          TextField(
            controller: controller,
            maxLines: 6,
            style: TextStyle(color: palette.text, fontSize: 13.5),
            decoration: InputDecoration(
              hintText: 'Write your reply...',
              hintStyle: TextStyle(color: palette.muted, fontSize: 13),
              border: InputBorder.none,
            ),
          ),

          const SizedBox(height: 12),

          // Mini Format Bar: B, I, U, List, Link, Attach, Signature
          Row(
            children: [
              _MiniFormatIcon(label: 'B', isBold: true, palette: palette),
              const SizedBox(width: 8),
              _MiniFormatIcon(label: 'I', isItalic: true, palette: palette),
              const SizedBox(width: 8),
              _MiniFormatIcon(label: 'U', isUnderline: true, palette: palette),
              const SizedBox(width: 14),
              Icon(
                Icons.format_list_bulleted_rounded,
                size: 16,
                color: palette.muted,
              ),
              const SizedBox(width: 14),
              Icon(Icons.link_rounded, size: 16, color: palette.muted),
              const SizedBox(width: 14),
              Icon(Icons.attach_file_rounded, size: 16, color: palette.muted),
              const SizedBox(width: 14),
              Icon(Icons.draw_outlined, size: 16, color: palette.muted),
            ],
          ),

          const SizedBox(height: 16),

          // Action Row: Send reply (accent pill), Schedule, Discard
          Row(
            children: [
              MouseRegion(
                cursor: isSending
                    ? SystemMouseCursors.basic
                    : SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: isSending ? null : onSend,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 18,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: isSending
                          ? palette.accent.withValues(alpha: 0.6)
                          : palette.accent,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: Text(
                      isSending ? 'Sending…' : 'Send reply',
                      style: TextStyle(
                        color: palette.actionText,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 14,
                    vertical: 8,
                  ),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(16),
                  ),
                  child: Text(
                    'Schedule',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
              const Spacer(),
              Text(
                'Draft saved locally · Ctrl Enter to send',
                style: TextStyle(color: palette.muted, fontSize: 11),
              ),
              const SizedBox(width: 12),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: onDiscard,
                  child: Text(
                    'Discard',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _MiniFormatIcon extends StatelessWidget {
  final String label;
  final bool isBold;
  final bool isItalic;
  final bool isUnderline;
  final CelestialThemePalette palette;

  const _MiniFormatIcon({
    required this.label,
    this.isBold = false,
    this.isItalic = false,
    this.isUnderline = false,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 22,
      height: 22,
      alignment: Alignment.center,
      child: Text(
        label,
        style: TextStyle(
          color: palette.muted,
          fontSize: 12.5,
          fontWeight: isBold ? FontWeight.bold : FontWeight.w500,
          fontStyle: isItalic ? FontStyle.italic : FontStyle.normal,
          decoration: isUnderline
              ? TextDecoration.underline
              : TextDecoration.none,
        ),
      ),
    );
  }
}
