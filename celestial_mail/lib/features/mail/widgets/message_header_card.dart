import 'package:material_ui/material_ui.dart';

import '../../../core/models/email_account.dart';
import '../../../core/models/email_message.dart';
import '../../../core/models/email_tag.dart';
import '../../../core/theme/celestial_colors.dart';
import '../../../core/widgets/receiving_account_badge.dart';
import '../mail_provider.dart';

/// Reusable message header component for the email reading view.
/// Displays subject heading, labels/tags, sender avatar/name/email,
/// recipient details, received date/time, account badge, and category selector.
class MessageHeaderCard extends StatelessWidget {
  final EmailMessage message;
  final EmailAccount account;
  final List<EmailTag> allTags;
  final List<String> availableCategories;
  final String dateStr;
  final String timeStr;
  final bool isRecipientDetailsExpanded;
  final VoidCallback onToggleRecipientDetails;
  final ValueChanged<String> onSelectCategory;
  final VoidCallback onCreateCustomCategory;

  const MessageHeaderCard({
    super.key,
    required this.message,
    required this.account,
    required this.allTags,
    required this.availableCategories,
    required this.dateStr,
    required this.timeStr,
    required this.isRecipientDetailsExpanded,
    required this.onToggleRecipientDetails,
    required this.onSelectCategory,
    required this.onCreateCustomCategory,
  });

  String _getInitials(String name, String address) {
    final source = name.trim().isNotEmpty ? name.trim() : address.trim();
    final parts = source
        .split(RegExp(r'\s+'))
        .where((p) => p.isNotEmpty)
        .toList();
    if (parts.isEmpty) return 'U';
    if (parts.length == 1) return parts[0][0].toUpperCase();
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final recipientSummary = message.toRecipients.isNotEmpty
        ? message.toRecipients.join(', ')
        : 'me';
    final senderDisplay = message.senderName.trim().isNotEmpty
        ? message.senderName.trim()
        : message.senderAddress;

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        color: palette.soft.withValues(alpha: palette.isDark ? 0.36 : 0.42),
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Labels / Tags Row
          if (message.tagIds.isNotEmpty) ...[
            Wrap(
              spacing: 6,
              runSpacing: 6,
              children: message.tagIds.map((tagId) {
                final tag = allTags.firstWhere(
                  (t) => t.id == tagId,
                  orElse: () => EmailTag(
                    id: tagId,
                    name: tagId,
                    color: const Color(0xFF3B82F6),
                  ),
                );
                return Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 9,
                    vertical: 3,
                  ),
                  decoration: BoxDecoration(
                    color: tag.color.withValues(
                      alpha: palette.isDark ? 0.18 : 0.12,
                    ),
                    borderRadius: BorderRadius.circular(6),
                    border: Border.all(
                      color: tag.color.withValues(alpha: 0.4),
                      width: 0.8,
                    ),
                  ),
                  child: Text(
                    tag.name,
                    style: TextStyle(
                      color: tag.color,
                      fontSize: 11,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                );
              }).toList(),
            ),
            const SizedBox(height: 10),
          ],

          // Subject Heading
          SelectableText(
            message.subject,
            style: TextStyle(
              fontSize: 22,
              fontWeight: FontWeight.w700,
              color: palette.text,
              letterSpacing: -0.35,
              height: 1.26,
            ),
          ),

          const SizedBox(height: 14),

          // Sender Row + Received Date/Time
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Container(
                width: 40,
                height: 40,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: palette.selectedCard,
                  border: Border.all(color: palette.border, width: 0.8),
                ),
                alignment: Alignment.center,
                child: Text(
                  _getInitials(message.senderName, message.senderAddress),
                  style: TextStyle(
                    color: palette.isDark
                        ? const Color(0xFFBAC7FF)
                        : palette.accent,
                    fontSize: 13.5,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    RichText(
                      text: TextSpan(
                        children: [
                          TextSpan(
                            text: senderDisplay,
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 14,
                              fontWeight: FontWeight.w700,
                            ),
                          ),
                          if (message.senderAddress.trim().isNotEmpty)
                            TextSpan(
                              text: ' <${message.senderAddress}>',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 12.5,
                                fontWeight: FontWeight.w400,
                              ),
                            ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 2),
                    InkWell(
                      borderRadius: BorderRadius.circular(4),
                      onTap: onToggleRecipientDetails,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(vertical: 2),
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Flexible(
                              child: Text(
                                'To $recipientSummary',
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
                              isRecipientDetailsExpanded
                                  ? Icons.keyboard_arrow_up_rounded
                                  : Icons.keyboard_arrow_down_rounded,
                              size: 14,
                              color: palette.muted,
                            ),
                          ],
                        ),
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 10),
              Column(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Text(
                    dateStr,
                    style: TextStyle(
                      color: palette.textSecondary,
                      fontSize: 11.5,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    timeStr,
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 11.5,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
            ],
          ),

          if (isRecipientDetailsExpanded) ...[
            const SizedBox(height: 10),
            Container(
              width: double.infinity,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
              decoration: BoxDecoration(
                color: palette.content,
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: palette.border),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  _DetailLine(
                    label: 'From',
                    value: '${message.senderName} <${message.senderAddress}>',
                    palette: palette,
                  ),
                  _DetailLine(
                    label: 'To',
                    value: recipientSummary,
                    palette: palette,
                  ),
                  if (message.ccRecipients.isNotEmpty)
                    _DetailLine(
                      label: 'Cc',
                      value: message.ccRecipients.join(', '),
                      palette: palette,
                    ),
                  _DetailLine(
                    label: 'Date',
                    value: '$dateStr · $timeStr',
                    palette: palette,
                  ),
                ],
              ),
            ),
          ],

          const SizedBox(height: 12),

          // Account Identification + Category Selector
          Wrap(
            spacing: 8,
            runSpacing: 6,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (account.isValid)
                ReceivingAccountBadge(account: account, showPrefix: true),
              PopupMenuButton<String>(
                tooltip: message.categoryOverridden
                    ? 'Category pinned by you. Click to change.'
                    : 'Inbox category (click to change)',
                color: palette.content,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(10),
                  side: BorderSide(color: palette.border),
                ),
                onSelected: (cat) {
                  if (cat == '__custom__') {
                    onCreateCustomCategory();
                  } else {
                    onSelectCategory(cat);
                  }
                },
                itemBuilder: (_) => [
                  for (final c in availableCategories)
                    PopupMenuItem<String>(
                      value: c,
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Icon(
                            message.category.toLowerCase() == c
                                ? Icons.check_rounded
                                : Icons.label_outline_rounded,
                            size: 14,
                            color: message.category.toLowerCase() == c
                                ? palette.accent
                                : palette.muted,
                          ),
                          const SizedBox(width: 8),
                          Text(
                            formatCategoryLabel(c),
                            style: TextStyle(color: palette.text, fontSize: 12.5),
                          ),
                        ],
                      ),
                    ),
                  const PopupMenuDivider(),
                  PopupMenuItem<String>(
                    value: '__custom__',
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(Icons.add_rounded, size: 14, color: palette.accent),
                        const SizedBox(width: 8),
                        Text(
                          'New Custom Category…',
                          style: TextStyle(
                            color: palette.accent,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
                child: Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 9,
                    vertical: 3.5,
                  ),
                  decoration: BoxDecoration(
                    color: palette.content,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(
                      color: message.categoryOverridden
                          ? palette.accent.withValues(alpha: 0.45)
                          : palette.border,
                    ),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        message.categoryOverridden
                            ? Icons.lock_outline_rounded
                            : Icons.category_outlined,
                        size: 12,
                        color: message.categoryOverridden
                            ? palette.accent
                            : palette.muted,
                      ),
                      const SizedBox(width: 5),
                      Text(
                        formatCategoryLabel(message.category),
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 11,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      const SizedBox(width: 2),
                      Icon(
                        Icons.arrow_drop_down_rounded,
                        size: 14,
                        color: palette.muted,
                      ),
                    ],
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

class _DetailLine extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;

  const _DetailLine({
    required this.label,
    required this.value,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 44,
            child: Text(
              label,
              style: TextStyle(
                color: palette.muted,
                fontSize: 11.5,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
          Expanded(
            child: SelectableText(
              value,
              style: TextStyle(color: palette.textSecondary, fontSize: 11.5),
            ),
          ),
        ],
      ),
    );
  }
}
