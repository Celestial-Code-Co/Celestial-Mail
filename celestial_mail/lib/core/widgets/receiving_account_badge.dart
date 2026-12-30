import 'package:material_ui/material_ui.dart';

import '../models/email_account.dart';
import '../theme/celestial_colors.dart';

/// Compact, clickable badge identifying which connected account received a message.
class ReceivingAccountBadge extends StatelessWidget {
  final EmailAccount? account;
  final bool compact;
  final bool showPrefix;

  const ReceivingAccountBadge({
    super.key,
    required this.account,
    this.compact = false,
    this.showPrefix = false,
  });

  Color _badgeAccent(EmailAccount acc, CelestialThemePalette palette) {
    if (acc.incomingProtocol.toLowerCase() == 'pop3' ||
        acc.providerType == ProviderType.genericPop3) {
      return palette.isDark ? const Color(0xFFF59E0B) : const Color(0xFFD97706);
    }
    switch (acc.providerType) {
      case ProviderType.gmail:
        return palette.isDark ? const Color(0xFF60A5FA) : const Color(0xFF2563EB);
      case ProviderType.microsoft365:
      case ProviderType.outlook:
        return palette.isDark ? const Color(0xFF38BDF8) : const Color(0xFF0284C7);
      case ProviderType.icloud:
        return palette.isDark ? const Color(0xFFA78BFA) : const Color(0xFF7C3AED);
      case ProviderType.yahoo:
        return palette.isDark ? const Color(0xFFC084FC) : const Color(0xFF9333EA);
      case ProviderType.localArchive:
        return palette.muted;
      case ProviderType.genericPop3:
      case ProviderType.genericImap:
        return palette.isDark ? const Color(0xFF34D399) : const Color(0xFF059669);
    }
  }

  void _showAccountDetails(BuildContext context, EmailAccount acc) {
    final palette = CelestialThemePalette.of(context);
    showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: palette.content,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(14),
          side: BorderSide(color: palette.border),
        ),
        title: Row(
          children: [
            Icon(Icons.account_circle_outlined, color: palette.accent, size: 22),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                acc.displayName.isNotEmpty ? acc.displayName : acc.emailAddress,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 16,
                  fontWeight: FontWeight.w700,
                ),
                overflow: TextOverflow.ellipsis,
              ),
            ),
          ],
        ),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            _DetailRow(label: 'Email', value: acc.emailAddress, palette: palette),
            _DetailRow(
              label: 'Provider',
              value: acc.providerLabel,
              palette: palette,
            ),
            _DetailRow(
              label: 'Connection',
              value: acc.connectionBadgeLabel,
              palette: palette,
            ),
            _DetailRow(
              label: 'Protocol',
              value: acc.incomingProtocol.toUpperCase(),
              palette: palette,
            ),
            if (acc.imapHost.isNotEmpty)
              _DetailRow(
                label: 'Incoming Server',
                value: '${acc.imapHost}:${acc.imapPort}',
                palette: palette,
              ),
            if (acc.smtpHost.isNotEmpty)
              _DetailRow(
                label: 'Outgoing Server',
                value: '${acc.smtpHost}:${acc.smtpPort}',
                palette: palette,
              ),
            _DetailRow(
              label: 'Messages',
              value: '${acc.totalCount} total · ${acc.unreadCount} unread',
              palette: palette,
            ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final acc = account;
    if (acc == null || !acc.isValid) return const SizedBox.shrink();

    final palette = CelestialThemePalette.of(context);
    final accent = _badgeAccent(acc, palette);
    final name = acc.displayName.trim().isNotEmpty
        ? acc.displayName.trim()
        : acc.emailAddress.split('@').first;
    final label = compact
        ? name
        : '$name | ${acc.emailAddress} | ${acc.connectionBadgeLabel}';

    final pill = InkWell(
      onTap: () => _showAccountDetails(context, acc),
      borderRadius: BorderRadius.circular(6),
      child: Container(
        padding: EdgeInsets.symmetric(
          horizontal: compact ? 6 : 8,
          vertical: compact ? 2 : 3.5,
        ),
        decoration: BoxDecoration(
          color: accent.withValues(alpha: palette.isDark ? 0.14 : 0.10),
          borderRadius: BorderRadius.circular(6),
          border: Border.all(
            color: accent.withValues(alpha: palette.isDark ? 0.35 : 0.28),
            width: 0.9,
          ),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: compact ? 5 : 6,
              height: compact ? 5 : 6,
              decoration: BoxDecoration(
                color: accent,
                shape: BoxShape.circle,
              ),
            ),
            const SizedBox(width: 5),
            Flexible(
              child: Text(
                label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  color: palette.isDark ? palette.text : palette.text,
                  fontSize: compact ? 10.5 : 11.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ),
          ],
        ),
      ),
    );

    if (!showPrefix) return pill;

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(
          child: Text(
            'Received by: ',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: palette.muted,
              fontSize: 11.5,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
        Flexible(child: pill),
      ],
    );
  }
}

class _DetailRow extends StatelessWidget {
  final String label;
  final String value;
  final CelestialThemePalette palette;

  const _DetailRow({
    required this.label,
    required this.value,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 115,
            child: Text(
              label,
              style: TextStyle(
                color: palette.muted,
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
          Expanded(
            child: Text(
              value,
              style: TextStyle(color: palette.text, fontSize: 12),
            ),
          ),
        ],
      ),
    );
  }
}
