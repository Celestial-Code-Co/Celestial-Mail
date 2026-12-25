import 'package:flutter/material.dart';

import '../models/email_account.dart';
import '../models/sync_status.dart';
import '../theme/celestial_colors.dart';

/// Uppercase section label used across sidebar and workspace headers.
class CelestialSectionHeader extends StatelessWidget {
  final String label;
  final Widget? trailing;
  final EdgeInsetsGeometry padding;

  const CelestialSectionHeader({
    super.key,
    required this.label,
    this.trailing,
    this.padding = const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Padding(
      padding: padding,
      child: Row(
        children: [
          Expanded(
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                color: palette.muted,
                fontSize: 10.5,
                fontWeight: FontWeight.w700,
                letterSpacing: 1.0,
              ),
            ),
          ),
          if (trailing != null) trailing!,
        ],
      ),
    );
  }
}

/// Reusable breadcrumb trail for inbox, reading view, and workspace pages.
class CelestialBreadcrumbs extends StatelessWidget {
  final List<({String label, VoidCallback? onTap})> items;

  const CelestialBreadcrumbs({super.key, required this.items});

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Wrap(
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 4,
      runSpacing: 2,
      children: [
        for (int i = 0; i < items.length; i++) ...[
          if (i > 0)
            Icon(
              Icons.chevron_right_rounded,
              size: 13,
              color: palette.muted.withValues(alpha: 0.75),
            ),
          if (items[i].onTap != null && i < items.length - 1)
            InkWell(
              onTap: items[i].onTap,
              borderRadius: BorderRadius.circular(4),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 1),
                child: Text(
                  items[i].label,
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11.5,
                    fontWeight: FontWeight.w500,
                  ),
                ),
              ),
            )
          else
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 1),
              child: Text(
                items[i].label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  color: i == items.length - 1
                      ? palette.textSecondary
                      : palette.muted,
                  fontSize: 11.5,
                  fontWeight: i == items.length - 1
                      ? FontWeight.w600
                      : FontWeight.w500,
                ),
              ),
            ),
        ],
      ],
    );
  }
}

/// Reusable Apple-inspired Account Selector for the sidebar.
/// Displays account name, email, avatar initials, and sync indicator,
/// with a menu to switch between All Accounts, specific accounts, or Add Account.
class CelestialAccountSelector extends StatefulWidget {
  final List<EmailAccount> accounts;
  final EmailAccount activeAccount;
  final String? selectedAccountId;
  final VoidCallback onSelectUnified;
  final ValueChanged<EmailAccount> onSelectAccount;
  final VoidCallback onAddAccount;
  final ValueChanged<EmailAccount>? onSyncAccount;

  const CelestialAccountSelector({
    super.key,
    required this.accounts,
    required this.activeAccount,
    required this.selectedAccountId,
    required this.onSelectUnified,
    required this.onSelectAccount,
    required this.onAddAccount,
    this.onSyncAccount,
  });

  @override
  State<CelestialAccountSelector> createState() =>
      _CelestialAccountSelectorState();
}

class _CelestialAccountSelectorState extends State<CelestialAccountSelector> {
  bool _isHovered = false;

  Color _dotColor(SyncConnectionState state, CelestialThemePalette palette) {
    switch (state) {
      case SyncConnectionState.upToDate:
        return palette.statusOnline;
      case SyncConnectionState.connecting:
      case SyncConnectionState.synchronizing:
      case SyncConnectionState.partiallySynchronized:
        return Colors.amber;
      case SyncConnectionState.authenticationRequired:
      case SyncConnectionState.synchronizationFailed:
        return palette.danger;
      case SyncConnectionState.notConnected:
      case SyncConnectionState.offline:
      case SyncConnectionState.syncPaused:
      case SyncConnectionState.cancelled:
        return palette.muted;
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final selectedAcc = widget.selectedAccountId != null
        ? widget.accounts
                  .where((a) => a.id == widget.selectedAccountId)
                  .firstOrNull ??
              widget.activeAccount
        : widget.activeAccount;

    final hasAccounts = widget.accounts.isNotEmpty;
    final isUnified = hasAccounts && widget.selectedAccountId == null;

    final String titleText;
    final String subtitleText;
    final String avatarText;
    final Color statusColor;

    if (!hasAccounts) {
      titleText = 'No Account';
      subtitleText = 'Click to add an email account';
      avatarText = '+';
      statusColor = palette.muted;
    } else if (isUnified && widget.accounts.length > 1) {
      titleText = 'All Accounts';
      subtitleText = selectedAcc.isValid
          ? '${selectedAcc.emailAddress} (+${widget.accounts.length - 1})'
          : '${widget.accounts.length} connected';
      avatarText = 'ALL';
      statusColor = palette.statusOnline;
    } else {
      titleText = selectedAcc.displayName.isNotEmpty
          ? selectedAcc.displayName
          : selectedAcc.emailAddress;
      subtitleText = selectedAcc.emailAddress;
      avatarText = selectedAcc.initials;
      statusColor = _dotColor(selectedAcc.syncState, palette);
    }

    return PopupMenuButton<String>(
      tooltip: 'Switch account',
      color: palette.content,
      offset: const Offset(0, 50),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: BorderSide(color: palette.border),
      ),
      onSelected: (value) {
        if (value == '__add__') {
          widget.onAddAccount();
        } else if (value == '__unified__') {
          widget.onSelectUnified();
        } else if (value.startsWith('sync:')) {
          final id = value.substring(5);
          final acc = widget.accounts.where((a) => a.id == id).firstOrNull;
          if (acc != null) widget.onSyncAccount?.call(acc);
        } else {
          final acc = widget.accounts.where((a) => a.id == value).firstOrNull;
          if (acc != null) widget.onSelectAccount(acc);
        }
      },
      itemBuilder: (context) => [
        PopupMenuItem<String>(
          enabled: false,
          height: 28,
          child: Text(
            'ACCOUNTS',
            style: TextStyle(
              color: palette.muted,
              fontSize: 10,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.9,
            ),
          ),
        ),
        if (widget.accounts.length > 1)
          PopupMenuItem<String>(
            value: '__unified__',
            child: Row(
              children: [
                Icon(
                  Icons.all_inbox_outlined,
                  size: 16,
                  color: widget.selectedAccountId == null
                      ? palette.accent
                      : palette.muted,
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    'All Accounts (Unified)',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 12.5,
                      fontWeight: widget.selectedAccountId == null
                          ? FontWeight.w600
                          : FontWeight.w400,
                    ),
                  ),
                ),
                if (widget.selectedAccountId == null)
                  Icon(Icons.check_rounded, size: 15, color: palette.accent),
              ],
            ),
          ),
        for (final acc in widget.accounts)
          PopupMenuItem<String>(
            value: acc.id,
            child: Row(
              children: [
                Container(
                  width: 8,
                  height: 8,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: _dotColor(acc.syncState, palette),
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        acc.displayName.isNotEmpty
                            ? acc.displayName
                            : acc.emailAddress,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: widget.selectedAccountId == acc.id
                              ? FontWeight.w600
                              : FontWeight.w500,
                        ),
                      ),
                      Text(
                        acc.emailAddress,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                    ],
                  ),
                ),
                if (acc.unreadCount > 0) ...[
                  const SizedBox(width: 6),
                  Text(
                    '${acc.unreadCount}',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 11,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
                if (widget.selectedAccountId == acc.id) ...[
                  const SizedBox(width: 6),
                  Icon(Icons.check_rounded, size: 15, color: palette.accent),
                ],
              ],
            ),
          ),
        if (widget.accounts.isNotEmpty) const PopupMenuDivider(),
        PopupMenuItem<String>(
          value: '__add__',
          child: Row(
            children: [
              Icon(Icons.add_rounded, size: 16, color: palette.accent),
              const SizedBox(width: 8),
              Text(
                'Add account…',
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
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => setState(() => _isHovered = true),
        onExit: (_) => setState(() => _isHovered = false),
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          decoration: BoxDecoration(
            color: _isHovered
                ? palette.hover
                : palette.content.withValues(alpha: palette.isDark ? 0.55 : 0.78),
            borderRadius: BorderRadius.circular(10),
            border: Border.all(
              color: _isHovered
                  ? palette.accent.withValues(alpha: 0.35)
                  : palette.border,
              width: 1.0,
            ),
          ),
          child: Row(
            children: [
              Stack(
                clipBehavior: Clip.none,
                children: [
                  Container(
                    width: 28,
                    height: 28,
                    decoration: BoxDecoration(
                      color: palette.accent.withValues(alpha: 0.14),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    alignment: Alignment.center,
                    child: Text(
                      avatarText,
                      style: TextStyle(
                        color: palette.accent,
                        fontSize: avatarText.length > 2 ? 9.5 : 11,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                  ),
                  if (hasAccounts)
                    Positioned(
                      right: -2,
                      bottom: -2,
                      child: Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: statusColor,
                          border: Border.all(color: palette.surface, width: 1.5),
                        ),
                      ),
                    ),
                ],
              ),
              const SizedBox(width: 9),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      titleText,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    Text(
                      subtitleText,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(color: palette.muted, fontSize: 10.5),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 4),
              Icon(
                Icons.unfold_more_rounded,
                size: 15,
                color: palette.muted,
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Reusable Search Bar (Apple Spotlight-inspired) with clear, index toggle,
/// advanced filter trigger, and optional keyboard shortcut hint.
class CelestialSearchBar extends StatefulWidget {
  final TextEditingController controller;
  final FocusNode? focusNode;
  final String hintText;
  final bool useSearchIndex;
  final bool showSearchIndexToggle;
  final bool showAdvancedFilterButton;
  final bool showShortcutBadge;
  final bool showClearButton;
  final double height;
  final double maxWidth;
  final ValueChanged<String>? onChanged;
  final ValueChanged<String>? onSubmitted;
  final VoidCallback? onClear;
  final VoidCallback? onToggleSearchIndex;
  final VoidCallback? onOpenAdvancedSearch;

  const CelestialSearchBar({
    super.key,
    required this.controller,
    this.focusNode,
    this.hintText = 'Search your mail',
    this.useSearchIndex = true,
    this.showSearchIndexToggle = true,
    this.showAdvancedFilterButton = true,
    this.showShortcutBadge = true,
    this.showClearButton = false,
    this.height = 36,
    this.maxWidth = 580,
    this.onChanged,
    this.onSubmitted,
    this.onClear,
    this.onToggleSearchIndex,
    this.onOpenAdvancedSearch,
  });

  @override
  State<CelestialSearchBar> createState() => _CelestialSearchBarState();
}

class _CelestialSearchBarState extends State<CelestialSearchBar> {
  bool _isHovered = false;
  bool _isFocused = false;
  late final FocusNode _effectiveFocusNode;
  bool _ownsFocusNode = false;

  @override
  void initState() {
    super.initState();
    if (widget.focusNode != null) {
      _effectiveFocusNode = widget.focusNode!;
    } else {
      _effectiveFocusNode = FocusNode();
      _ownsFocusNode = true;
    }
    _effectiveFocusNode.addListener(_onFocusChange);
  }

  void _onFocusChange() {
    final focused = _effectiveFocusNode.hasFocus;
    if (mounted && _isFocused != focused) {
      setState(() => _isFocused = focused);
    }
  }

  @override
  void dispose() {
    _effectiveFocusNode.removeListener(_onFocusChange);
    if (_ownsFocusNode) {
      _effectiveFocusNode.dispose();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final showClear = widget.showClearButton || widget.controller.text.isNotEmpty;

    return MouseRegion(
      cursor: SystemMouseCursors.text,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: AnimatedContainer(
        key: const ValueKey('global-mail-search-surface'),
        duration: const Duration(milliseconds: 150),
        curve: Curves.easeOut,
        height: widget.height,
        constraints: BoxConstraints(maxWidth: widget.maxWidth),
        decoration: BoxDecoration(
          color: palette.search,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(
            color: _isFocused
                ? palette.accent
                : (_isHovered
                      ? palette.accent.withValues(alpha: 0.45)
                      : palette.searchBorder),
            width: _isFocused ? 1.4 : 1.0,
          ),
          boxShadow: _isFocused
              ? [
                  BoxShadow(
                    color: palette.accent.withValues(alpha: 0.14),
                    blurRadius: 8,
                    offset: const Offset(0, 1),
                  ),
                ]
              : const [],
        ),
        child: Row(
          children: [
            const SizedBox(width: 11),
            Icon(
              Icons.search_rounded,
              size: 16,
              color: _isFocused ? palette.accent : palette.muted,
            ),
            const SizedBox(width: 8),
            Expanded(
              child: TextField(
                controller: widget.controller,
                focusNode: _effectiveFocusNode,
                cursorColor: palette.accent,
                style: TextStyle(color: palette.text, fontSize: 13),
                onSubmitted: widget.onSubmitted,
                onChanged: widget.onChanged,
                decoration: InputDecoration(
                  hintText: widget.hintText,
                  hintStyle: TextStyle(color: palette.muted, fontSize: 12.5),
                  filled: false,
                  fillColor: Colors.transparent,
                  border: InputBorder.none,
                  enabledBorder: InputBorder.none,
                  focusedBorder: InputBorder.none,
                  isDense: true,
                  contentPadding: EdgeInsets.zero,
                ),
              ),
            ),
            if (showClear && widget.onClear != null)
              _SearchInlineButton(
                icon: Icons.close_rounded,
                tooltip: 'Clear search',
                color: palette.textSecondary,
                palette: palette,
                onPressed: widget.onClear!,
              ),
            if (widget.showSearchIndexToggle && widget.onToggleSearchIndex != null)
              _SearchInlineButton(
                icon: Icons.storage_rounded,
                tooltip: widget.useSearchIndex
                    ? 'Indexed full-text search is on. Press Enter to search all local mail.'
                    : 'Indexed full-text search is off. Press Enter to use a broad match.',
                color: widget.useSearchIndex
                    ? palette.accent
                    : palette.textSecondary,
                palette: palette,
                selected: widget.useSearchIndex,
                onPressed: widget.onToggleSearchIndex!,
              ),
            if (widget.showAdvancedFilterButton &&
                widget.onOpenAdvancedSearch != null)
              _SearchInlineButton(
                icon: Icons.tune_rounded,
                tooltip: 'Advanced Search Options',
                color: palette.textSecondary,
                palette: palette,
                onPressed: widget.onOpenAdvancedSearch!,
              ),
            if (widget.showShortcutBadge) ...[
              const SizedBox(width: 4),
              Container(
                margin: const EdgeInsets.only(right: 9),
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2.5),
                decoration: BoxDecoration(
                  color: palette.soft,
                  borderRadius: BorderRadius.circular(5),
                  border: Border.all(color: palette.border, width: 1.0),
                ),
                child: Text(
                  'Ctrl K',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 10,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ] else
              const SizedBox(width: 6),
          ],
        ),
      ),
    );
  }
}

class _SearchInlineButton extends StatelessWidget {
  final IconData icon;
  final String tooltip;
  final Color color;
  final CelestialThemePalette palette;
  final VoidCallback onPressed;
  final bool selected;

  const _SearchInlineButton({
    required this.icon,
    required this.tooltip,
    required this.color,
    required this.palette,
    required this.onPressed,
    this.selected = false,
  });

  @override
  Widget build(BuildContext context) {
    return IconButton(
      tooltip: tooltip,
      onPressed: onPressed,
      icon: Icon(icon, size: 15.5),
      visualDensity: VisualDensity.compact,
      style: IconButton.styleFrom(
        foregroundColor: color,
        backgroundColor: selected
            ? palette.accent.withValues(alpha: 0.14)
            : Colors.transparent,
        hoverColor: palette.hover,
        padding: EdgeInsets.zero,
        minimumSize: const Size(28, 28),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(7)),
      ),
    );
  }
}

/// Reusable horizontal Category Chips bar.
class CelestialCategoryChips extends StatelessWidget {
  final List<({String id, String label})> categories;
  final String selectedId;
  final ValueChanged<String> onSelected;
  final EdgeInsetsGeometry padding;

  const CelestialCategoryChips({
    super.key,
    required this.categories,
    required this.selectedId,
    required this.onSelected,
    this.padding = const EdgeInsets.symmetric(horizontal: 14),
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return SizedBox(
      height: 28,
      child: ClipRect(
        child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          padding: padding,
          child: Row(
            children: [
              for (int idx = 0; idx < categories.length; idx++) ...[
                if (idx > 0) const SizedBox(width: 6),
                () {
                  final cat = categories[idx];
                  final selected = selectedId == cat.id;
                  return MouseRegion(
                    cursor: SystemMouseCursors.click,
                    child: GestureDetector(
                      onTap: () => onSelected(cat.id),
                      child: AnimatedContainer(
                        duration: const Duration(milliseconds: 140),
                        padding: const EdgeInsets.symmetric(
                          horizontal: 10,
                          vertical: 4,
                        ),
                        decoration: BoxDecoration(
                          color: selected
                              ? palette.accent.withValues(alpha: 0.14)
                              : palette.soft.withValues(alpha: 0.72),
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(
                            color: selected
                                ? palette.accent.withValues(alpha: 0.42)
                                : palette.border.withValues(alpha: 0.65),
                            width: 0.9,
                          ),
                        ),
                        alignment: Alignment.center,
                        child: Text(
                          cat.label,
                          style: TextStyle(
                            fontSize: 11.5,
                            fontWeight: selected
                                ? FontWeight.w600
                                : FontWeight.w500,
                            color: selected
                                ? palette.accent
                                : palette.textSecondary,
                          ),
                        ),
                      ),
                    ),
                  );
                }(),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// Reusable compact toolbar button with icon and optional label.
class CelestialToolbarButton extends StatefulWidget {
  final IconData icon;
  final String? label;
  final String? tooltip;
  final VoidCallback? onTap;
  final bool isHighlighted;
  final Color? iconColor;
  final bool isPrimary;

  const CelestialToolbarButton({
    super.key,
    required this.icon,
    this.label,
    this.tooltip,
    this.onTap,
    this.isHighlighted = false,
    this.iconColor,
    this.isPrimary = false,
  });

  @override
  State<CelestialToolbarButton> createState() => _CelestialToolbarButtonState();
}

class _CelestialToolbarButtonState extends State<CelestialToolbarButton> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final enabled = widget.onTap != null;

    Color bg = Colors.transparent;
    if (widget.isPrimary) {
      bg = _isHovered ? palette.accentHover : palette.accent;
    } else if (widget.isHighlighted) {
      bg = palette.accent.withValues(alpha: 0.14);
    } else if (_isHovered && enabled) {
      bg = palette.hover;
    }

    final fgIcon = widget.isPrimary
        ? palette.actionText
        : (widget.iconColor ??
              (widget.isHighlighted
                  ? palette.accent
                  : (_isHovered && enabled ? palette.text : palette.muted)));

    final fgText = widget.isPrimary
        ? palette.actionText
        : (widget.isHighlighted
              ? palette.accent
              : (_isHovered && enabled ? palette.text : palette.textSecondary));

    Widget btn = MouseRegion(
      cursor: enabled ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          height: 30,
          padding: EdgeInsets.symmetric(
            horizontal: widget.label != null ? 10 : 7,
          ),
          decoration: BoxDecoration(
            color: bg,
            borderRadius: BorderRadius.circular(7),
            border: widget.isPrimary
                ? null
                : Border.all(
                    color: _isHovered && enabled
                        ? palette.border
                        : Colors.transparent,
                    width: 0.8,
                  ),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                widget.icon,
                size: 15.5,
                color: enabled ? fgIcon : palette.muted.withValues(alpha: 0.45),
              ),
              if (widget.label != null) ...[
                const SizedBox(width: 6),
                Text(
                  widget.label!,
                  style: TextStyle(
                    color: enabled
                        ? fgText
                        : palette.muted.withValues(alpha: 0.45),
                    fontSize: 12,
                    fontWeight: widget.isPrimary || widget.isHighlighted
                        ? FontWeight.w600
                        : FontWeight.w500,
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );

    if (widget.tooltip != null) {
      btn = Tooltip(message: widget.tooltip!, child: btn);
    }
    return btn;
  }
}

/// Reusable Action Toolbar container with subtle bottom separator.
class CelestialActionToolbar extends StatelessWidget {
  final List<Widget> leading;
  final List<Widget> trailing;
  final double height;
  final EdgeInsetsGeometry padding;

  const CelestialActionToolbar({
    super.key,
    required this.leading,
    this.trailing = const [],
    this.height = 48,
    this.padding = const EdgeInsets.symmetric(horizontal: 16),
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Container(
      height: height,
      padding: padding,
      decoration: BoxDecoration(
        color: palette.content,
        border: Border(bottom: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: Row(
        children: [
          Expanded(
            child: SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: leading,
              ),
            ),
          ),
          if (trailing.isNotEmpty) ...[
            const SizedBox(width: 8),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: trailing,
            ),
          ],
        ],
      ),
    );
  }
}

/// Reusable Loading & Empty State surface.
class CelestialStateView extends StatelessWidget {
  final bool isLoading;
  final IconData icon;
  final String title;
  final String subtitle;
  final String? actionLabel;
  final IconData? actionIcon;
  final VoidCallback? onAction;

  const CelestialStateView({
    super.key,
    this.isLoading = false,
    required this.icon,
    required this.title,
    required this.subtitle,
    this.actionLabel,
    this.actionIcon,
    this.onAction,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 380),
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (isLoading)
                SizedBox(
                  width: 28,
                  height: 28,
                  child: CircularProgressIndicator(
                    strokeWidth: 2.4,
                    color: palette.accent,
                  ),
                )
              else
                Container(
                  width: 52,
                  height: 52,
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(14),
                    border: Border.all(color: palette.border),
                  ),
                  alignment: Alignment.center,
                  child: Icon(icon, size: 24, color: palette.muted),
                ),
              const SizedBox(height: 14),
              Text(
                title,
                textAlign: TextAlign.center,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 16,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 6),
              Text(
                subtitle,
                textAlign: TextAlign.center,
                style: TextStyle(
                  color: palette.muted,
                  fontSize: 12.5,
                  height: 1.45,
                ),
              ),
              if (actionLabel != null && onAction != null) ...[
                const SizedBox(height: 16),
                FilledButton.icon(
                  onPressed: onAction,
                  icon: Icon(actionIcon ?? Icons.add_rounded, size: 16),
                  label: Text(actionLabel!),
                  style: FilledButton.styleFrom(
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
            ],
          ),
        ),
      ),
    );
  }
}

/// Consistent dialog frame for Light & Dark themes.
class CelestialDialogShell extends StatelessWidget {
  final String title;
  final String? subtitle;
  final IconData? icon;
  final double width;
  final double? height;
  final Widget child;
  final List<Widget>? headerActions;

  const CelestialDialogShell({
    super.key,
    required this.title,
    this.subtitle,
    this.icon,
    this.width = 640,
    this.height,
    required this.child,
    this.headerActions,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Dialog(
      backgroundColor: palette.content,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: palette.border),
      ),
      child: ConstrainedBox(
        constraints: BoxConstraints(
          maxWidth: width,
          maxHeight: height ?? 640,
        ),
        child: Padding(
          padding: const EdgeInsets.all(20),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  if (icon != null) ...[
                    Container(
                      width: 30,
                      height: 30,
                      decoration: BoxDecoration(
                        color: palette.accent.withValues(alpha: 0.14),
                        borderRadius: BorderRadius.circular(8),
                      ),
                      alignment: Alignment.center,
                      child: Icon(icon, size: 17, color: palette.accent),
                    ),
                    const SizedBox(width: 10),
                  ],
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          title,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 16.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        if (subtitle != null && subtitle!.isNotEmpty)
                          Text(
                            subtitle!,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(color: palette.muted, fontSize: 11.5),
                          ),
                      ],
                    ),
                  ),
                  if (headerActions != null) ...headerActions!,
                  IconButton(
                    icon: Icon(Icons.close_rounded, color: palette.muted),
                    onPressed: () => Navigator.of(context).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 14),
              Flexible(child: child),
            ],
          ),
        ),
      ),
    );
  }
}
