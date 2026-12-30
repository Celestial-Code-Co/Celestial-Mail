import 'package:material_ui/material_ui.dart';

import '../../../core/models/email_account.dart';
import '../../../core/models/email_message.dart';
import '../../../core/theme/celestial_colors.dart';
import '../../../core/widgets/receiving_account_badge.dart';
import '../mail_provider.dart';

/// Reusable email list row supporting both compact split-pane layout
/// and spacious wide table layout with column alignment.
class EmailListRow extends StatefulWidget {
  final EmailMessage message;
  final EmailAccount? receivingAccount;
  final bool showAccountIndicator;
  final String dateTimeLabel;
  final bool isSelected;
  final bool isChecked;
  final bool isTableLayout;
  final int previewMaxLines;
  final VoidCallback onTap;
  final VoidCallback? onDoubleTap;
  final VoidCallback? onToggleCheck;
  final VoidCallback onToggleStar;

  const EmailListRow({
    super.key,
    required this.message,
    this.receivingAccount,
    this.showAccountIndicator = true,
    required this.dateTimeLabel,
    required this.isSelected,
    this.isChecked = false,
    this.isTableLayout = false,
    this.previewMaxLines = 2,
    required this.onTap,
    this.onDoubleTap,
    this.onToggleCheck,
    required this.onToggleStar,
  });

  @override
  State<EmailListRow> createState() => _EmailListRowState();
}

class _EmailListRowState extends State<EmailListRow> {
  bool _isHovered = false;
  DateTime? _lastTapAt;

  void _handleTap() {
    final now = DateTime.now();
    final isDouble =
        _lastTapAt != null &&
        now.difference(_lastTapAt!) < const Duration(milliseconds: 350);
    _lastTapAt = now;
    if (isDouble && widget.onDoubleTap != null) {
      widget.onDoubleTap!();
    } else {
      widget.onTap();
    }
  }

  String _getInitials(String name, String email) {
    final source = name.trim().isNotEmpty ? name.trim() : email.trim();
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
    final msg = widget.message;

    Color bgColor = Colors.transparent;
    Border? border;

    if (widget.isSelected) {
      bgColor = palette.selectedCard;
      border = Border.all(
        color: palette.accent.withValues(alpha: palette.isDark ? 0.38 : 0.28),
        width: 1.0,
      );
    } else if (_isHovered) {
      bgColor = palette.hover;
    }

    final senderDisplay = msg.senderName.trim().isNotEmpty
        ? msg.senderName.trim()
        : msg.senderAddress;
    final showSenderEmail =
        msg.senderAddress.trim().isNotEmpty &&
        msg.senderAddress.trim().toLowerCase() != senderDisplay.toLowerCase();
    final showAccountChip =
        widget.showAccountIndicator &&
        widget.receivingAccount != null &&
        widget.receivingAccount!.isValid;
    final categoryLabel = formatCategoryLabel(msg.category);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: _handleTap,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            AnimatedContainer(
              duration: const Duration(milliseconds: 120),
              margin: const EdgeInsets.symmetric(vertical: 1.5),
              padding: EdgeInsets.symmetric(
                horizontal: widget.isTableLayout ? 14 : 11,
                vertical: widget.isTableLayout ? 10 : 9,
              ),
              decoration: BoxDecoration(
                color: bgColor,
                borderRadius: BorderRadius.circular(9),
                border: border,
              ),
              child: widget.isTableLayout
                  ? _buildWideTableRow(
                      palette,
                      msg,
                      senderDisplay,
                      showSenderEmail,
                      showAccountChip,
                      categoryLabel,
                    )
                  : _buildCompactSplitRow(
                      palette,
                      msg,
                      senderDisplay,
                      showSenderEmail,
                      showAccountChip,
                      categoryLabel,
                    ),
            ),
            if (!widget.isSelected)
              Divider(
                height: 1,
                thickness: 0.6,
                indent: widget.isTableLayout ? 14 : 52,
                endIndent: 10,
                color: palette.line.withValues(alpha: 0.55),
              ),
          ],
        ),
      ),
    );
  }

  Widget _buildLeadingAvatarOrCheck(
    CelestialThemePalette palette,
    EmailMessage msg,
  ) {
    if (widget.isChecked || _isHovered) {
      return GestureDetector(
        onTap: widget.onToggleCheck,
        child: Container(
          width: 32,
          height: 32,
          alignment: Alignment.center,
          child: Icon(
            widget.isChecked
                ? Icons.check_box_rounded
                : Icons.check_box_outline_blank_rounded,
            size: 18,
            color: widget.isChecked ? palette.accent : palette.muted,
          ),
        ),
      );
    }
    return Container(
      width: 32,
      height: 32,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: widget.isSelected
            ? palette.accent.withValues(alpha: 0.18)
            : palette.soft,
        border: Border.all(
          color: palette.border.withValues(alpha: 0.8),
          width: 0.8,
        ),
      ),
      alignment: Alignment.center,
      child: Text(
        _getInitials(msg.senderName, msg.senderAddress),
        style: TextStyle(
          color: palette.isDark ? const Color(0xFFBAC7FF) : palette.accent,
          fontSize: 11,
          fontWeight: FontWeight.w700,
        ),
      ),
    );
  }

  Widget _buildCompactSplitRow(
    CelestialThemePalette palette,
    EmailMessage msg,
    String senderDisplay,
    bool showSenderEmail,
    bool showAccountChip,
    String categoryLabel,
  ) {
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _buildLeadingAvatarOrCheck(palette, msg),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              // Row 1: Unread dot + Sender name & email + Date/Time
              Row(
                children: [
                  if (!msg.isRead) ...[
                    Container(
                      width: 7,
                      height: 7,
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        color: palette.statusUnread,
                      ),
                    ),
                    const SizedBox(width: 6),
                  ],
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          senderDisplay,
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
                        if (showSenderEmail)
                          Text(
                            msg.senderAddress,
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11,
                            ),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                      ],
                    ),
                  ),
                  const SizedBox(width: 8),
                  Text(
                    widget.dateTimeLabel,
                    style: TextStyle(
                      color: msg.isRead ? palette.muted : palette.accent,
                      fontSize: 11,
                      fontWeight: msg.isRead
                          ? FontWeight.w400
                          : FontWeight.w600,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 4),
              // Row 2: Subject + Attachment/Important/Star indicators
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
                            ? FontWeight.w500
                            : FontWeight.w600,
                      ),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
                  if (msg.attachments.isNotEmpty ||
                      msg.isImportant ||
                      msg.isStarred ||
                      _isHovered) ...[
                    const SizedBox(width: 6),
                    Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (msg.attachments.isNotEmpty)
                          Padding(
                            padding: const EdgeInsets.only(right: 4),
                            child: Tooltip(
                              message:
                                  '${msg.attachments.length} attachment(s)',
                              child: Icon(
                                Icons.attach_file_rounded,
                                size: 13.5,
                                color: palette.muted,
                              ),
                            ),
                          ),
                        if (msg.isImportant)
                          Padding(
                            padding: const EdgeInsets.only(right: 4),
                            child: Icon(
                              Icons.label_important_rounded,
                              size: 13.5,
                              color: palette.accent,
                            ),
                          ),
                        if (msg.isStarred || _isHovered)
                          GestureDetector(
                            onTap: widget.onToggleStar,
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
                      ],
                    ),
                  ],
                ],
              ),
              if (widget.previewMaxLines > 0 &&
                  msg.snippet.trim().isNotEmpty) ...[
                const SizedBox(height: 3),
                Text(
                  msg.snippet.trim(),
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11.5,
                    height: 1.35,
                  ),
                  maxLines: widget.previewMaxLines,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
              const SizedBox(height: 6),
              Wrap(
                spacing: 6,
                runSpacing: 4,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  _CategoryBadge(label: categoryLabel, palette: palette),
                  if (showAccountChip)
                    ReceivingAccountBadge(
                      account: widget.receivingAccount,
                      compact: true,
                    ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _buildWideTableRow(
    CelestialThemePalette palette,
    EmailMessage msg,
    String senderDisplay,
    bool showSenderEmail,
    bool showAccountChip,
    String categoryLabel,
  ) {
    return Row(
      children: [
        // Read/Unread indicator + Checkbox/Avatar
        SizedBox(
          width: 14,
          child: !msg.isRead
              ? Center(
                  child: Container(
                    width: 7,
                    height: 7,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      color: palette.statusUnread,
                    ),
                  ),
                )
              : null,
        ),
        _buildLeadingAvatarOrCheck(palette, msg),
        const SizedBox(width: 10),
        // Sender Name & Email column
        Expanded(
          flex: 3,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                senderDisplay,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 13,
                  fontWeight: msg.isRead ? FontWeight.w500 : FontWeight.w700,
                ),
              ),
              if (showSenderEmail)
                Text(
                  msg.senderAddress,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: palette.muted, fontSize: 11),
                ),
            ],
          ),
        ),
        const SizedBox(width: 14),
        // Subject + Snippet column
        Expanded(
          flex: 5,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Row(
                children: [
                  Flexible(
                    child: Text(
                      msg.subject,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: msg.isRead
                            ? palette.textSecondary
                            : palette.text,
                        fontSize: 13,
                        fontWeight: msg.isRead
                            ? FontWeight.w500
                            : FontWeight.w600,
                      ),
                    ),
                  ),
                  if (showAccountChip) ...[
                    const SizedBox(width: 8),
                    ReceivingAccountBadge(
                      account: widget.receivingAccount,
                      compact: true,
                    ),
                  ],
                ],
              ),
              if (widget.previewMaxLines > 0 && msg.snippet.trim().isNotEmpty)
                Text(
                  msg.snippet.trim(),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: palette.muted, fontSize: 11.5),
                ),
            ],
          ),
        ),
        const SizedBox(width: 12),
        // Category column
        SizedBox(
          width: 96,
          child: Align(
            alignment: Alignment.centerLeft,
            child: _CategoryBadge(label: categoryLabel, palette: palette),
          ),
        ),
        const SizedBox(width: 8),
        // Attachment + Star indicators
        SizedBox(
          width: 52,
          child: Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              if (msg.attachments.isNotEmpty)
                Tooltip(
                  message: '${msg.attachments.length} attachment(s)',
                  child: Icon(
                    Icons.attach_file_rounded,
                    size: 14.5,
                    color: palette.muted,
                  ),
                ),
              const SizedBox(width: 6),
              GestureDetector(
                onTap: widget.onToggleStar,
                child: Icon(
                  msg.isStarred
                      ? Icons.star_rounded
                      : Icons.star_border_rounded,
                  size: 16,
                  color: msg.isStarred
                      ? const Color(0xFFFBBF24)
                      : (_isHovered
                            ? palette.muted
                            : palette.muted.withValues(alpha: 0.45)),
                ),
              ),
            ],
          ),
        ),
        const SizedBox(width: 12),
        // Received Date & Time
        SizedBox(
          width: 116,
          child: Text(
            widget.dateTimeLabel,
            textAlign: TextAlign.right,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: msg.isRead ? palette.muted : palette.accent,
              fontSize: 11.5,
              fontWeight: msg.isRead ? FontWeight.w400 : FontWeight.w600,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ),
      ],
    );
  }
}

class _CategoryBadge extends StatelessWidget {
  final String label;
  final CelestialThemePalette palette;

  const _CategoryBadge({required this.label, required this.palette});

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 2),
      decoration: BoxDecoration(
        color: palette.soft,
        borderRadius: BorderRadius.circular(5),
        border: Border.all(
          color: palette.border.withValues(alpha: 0.9),
          width: 0.7,
        ),
      ),
      child: Text(
        label,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: TextStyle(
          color: palette.textSecondary,
          fontSize: 10.5,
          fontWeight: FontWeight.w500,
        ),
      ),
    );
  }
}
