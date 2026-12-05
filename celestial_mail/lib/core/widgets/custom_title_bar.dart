import 'dart:ui' show ImageFilter;

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:window_manager/window_manager.dart';

import '../theme/celestial_colors.dart';
import '../../features/mail/mail_provider.dart';
import '../../features/accounts/add_account_dialog.dart';
import '../../features/navigation/navigation_provider.dart';

/// Clean, frameless Windows 11 title bar matching the CELESTIAL Mail PDF specification.
/// Top 36px minimal window header: Logo, draggable region, security guarantee text, and window controls.
class WindowTitleBar extends ConsumerStatefulWidget {
  const WindowTitleBar({super.key});

  @override
  ConsumerState<WindowTitleBar> createState() => _WindowTitleBarState();
}

class _WindowTitleBarState extends ConsumerState<WindowTitleBar> {
  bool _isMaximized = false;

  @override
  void initState() {
    super.initState();
    _checkMaximized();
  }

  void _checkMaximized() {
    try {
      final window = WindowManager.instance.getCurrent();
      if (window != null && mounted) {
        setState(() => _isMaximized = window.isMaximized);
      }
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return Container(
      height: 36,
      color: Colors.transparent,
      padding: const EdgeInsets.only(left: 16),
      child: Row(
        children: [
          // Left: App Brand & Icon
          DragToMoveArea(
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Image.asset(
                  'assets/images/CelestialMail_Logo_44x44.png',
                  width: 18,
                  height: 18,
                  fit: BoxFit.contain,
                ),
                const SizedBox(width: 8),
                Text(
                  'CELESTIAL',
                  style: TextStyle(
                    color: palette.text,
                    fontSize: 11.5,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 1.5,
                  ),
                ),
                const SizedBox(width: 5),
                Text(
                  'Mail',
                  style: TextStyle(
                    color: palette.textSecondary,
                    fontSize: 11.5,
                    fontWeight: FontWeight.w400,
                  ),
                ),
              ],
            ),
          ),

          // Center: Expanded Draggable Region
          Expanded(
            child: DragToMoveArea(child: Container(color: Colors.transparent)),
          ),

          // Right: Privacy & Security Guarantee text
          DragToMoveArea(
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  'Local-first · Remote images are under your control',
                  style: TextStyle(
                    color: palette.muted,
                    fontSize: 11,
                    fontWeight: FontWeight.w400,
                    letterSpacing: 0.2,
                  ),
                ),
                const SizedBox(width: 16),
              ],
            ),
          ),

          // Windows Window Controls (Minimize, Maximize/Restore, Close)
          _WindowControlButton(
            icon: Icons.remove,
            onPressed: () {
              try {
                WindowManager.instance.getCurrent()?.minimize();
              } catch (_) {}
            },
          ),
          _WindowControlButton(
            icon: _isMaximized
                ? Icons.filter_none_rounded
                : Icons.crop_square_rounded,
            iconSize: 13,
            onPressed: () {
              try {
                final win = WindowManager.instance.getCurrent();
                if (win != null) {
                  if (_isMaximized) {
                    win.unmaximize();
                  } else {
                    win.maximize();
                  }
                  setState(() => _isMaximized = !_isMaximized);
                }
              } catch (_) {}
            },
          ),
          _WindowControlButton(
            icon: Icons.close_rounded,
            isClose: true,
            onPressed: () {
              try {
                WindowManager.instance.getCurrent()?.close();
              } catch (_) {}
            },
          ),
        ],
      ),
    );
  }
}

class _WindowControlButton extends StatefulWidget {
  final IconData icon;
  final VoidCallback onPressed;
  final double iconSize;
  final bool isClose;

  const _WindowControlButton({
    required this.icon,
    required this.onPressed,
    this.iconSize = 14,
    this.isClose = false,
  });

  @override
  State<_WindowControlButton> createState() => _WindowControlButtonState();
}

class _WindowControlButtonState extends State<_WindowControlButton> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    Color bg = Colors.transparent;
    Color iconColor = palette.muted;

    if (_isHovered) {
      if (widget.isClose) {
        bg = const Color(0xFFE81123);
        iconColor = Colors.white;
      } else {
        bg = palette.hover;
        iconColor = palette.text;
      }
    }

    return MouseRegion(
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onPressed,
        child: Container(
          width: 44,
          height: 36,
          color: bg,
          alignment: Alignment.center,
          child: Icon(widget.icon, size: widget.iconSize, color: iconColor),
        ),
      ),
    );
  }
}

/// Action Header Bar sitting directly underneath the title bar:
/// Left: 'New message' pill button.
/// Right: 'Search your mail' box with Ctrl K badge, and top utility icons (Sync, Reading pane toggle, Notifications, User Avatar).
class ActionHeaderBar extends ConsumerStatefulWidget {
  const ActionHeaderBar({super.key});

  @override
  ConsumerState<ActionHeaderBar> createState() => _ActionHeaderBarState();
}

class _ActionHeaderBarState extends ConsumerState<ActionHeaderBar> {
  final TextEditingController _searchCtrl = TextEditingController();
  final FocusNode _searchFocusNode = FocusNode();
  bool _useSearchIndex = true;
  bool _isSearchHovered = false;
  bool _isSearchFocused = false;

  @override
  void initState() {
    super.initState();
    _searchFocusNode.addListener(_handleSearchFocusChanged);
  }

  void _handleSearchFocusChanged() {
    final hasFocus = _searchFocusNode.hasFocus;
    if (mounted && _isSearchFocused != hasFocus) {
      setState(() => _isSearchFocused = hasFocus);
    }
  }

  @override
  void dispose() {
    _searchFocusNode.removeListener(_handleSearchFocusChanged);
    _searchCtrl.dispose();
    _searchFocusNode.dispose();
    super.dispose();
  }

  Future<void> _submitGlobalSearch(String value) async {
    final query = value.trim();
    if (query.isEmpty) return;
    try {
      await ref
          .read(mailProvider.notifier)
          .performAdvancedSearch(quickQuery: query, useIndex: _useSearchIndex);
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('Search failed: $error')));
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);

    ref.listen<String>(mailProvider.select((s) => s.searchQuery), (prev, next) {
      if (_searchCtrl.text != next) {
        _searchCtrl.value = TextEditingValue(
          text: next,
          selection: TextSelection.collapsed(offset: next.length),
        );
      }
    });

    ref.listen<int>(navigationProvider.select((s) => s.searchFocusTick), (
      prev,
      next,
    ) {
      if (prev != next && mounted) {
        _searchFocusNode.requestFocus();
        _searchCtrl.selection = TextSelection(
          baseOffset: 0,
          extentOffset: _searchCtrl.text.length,
        );
      }
    });

    return Container(
      height: 52,
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Row(
        children: [
          // Left: New message Pill Button (aligned above sidebar, width: 200px)
          SizedBox(
            width: 200,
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
                  height: 40,
                  decoration: BoxDecoration(
                    color: palette.accent,
                    borderRadius: BorderRadius.circular(20),
                    boxShadow: [
                      BoxShadow(
                        color: palette.accent.withValues(
                          alpha: palette.isDark ? 0.25 : 0.15,
                        ),
                        blurRadius: 8,
                        offset: const Offset(0, 2),
                      ),
                    ],
                  ),
                  alignment: Alignment.center,
                  child: Text(
                    'New message',
                    style: TextStyle(
                      color: palette.actionText,
                      fontSize: 13.5,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ),
            ),
          ),

          const SizedBox(width: 14),

          // Search your mail input field with Ctrl K badge
          Expanded(
            child: ClipRRect(
              borderRadius: BorderRadius.circular(12),
              child: BackdropFilter(
                filter: ImageFilter.blur(sigmaX: 12, sigmaY: 12),
                child: MouseRegion(
                  cursor: SystemMouseCursors.text,
                  onEnter: (_) => setState(() => _isSearchHovered = true),
                  onExit: (_) => setState(() => _isSearchHovered = false),
                  child: AnimatedContainer(
                    key: const ValueKey('global-mail-search-surface'),
                    duration: const Duration(milliseconds: 180),
                    curve: Curves.easeOut,
                    height: 40,
                    constraints: const BoxConstraints(maxWidth: 580),
                    decoration: BoxDecoration(
                      color: palette.search,
                      borderRadius: BorderRadius.circular(12),
                      border: Border.all(
                        color: _isSearchFocused
                            ? palette.accent
                            : palette.searchBorder,
                        width: _isSearchFocused ? 1.5 : 1.0,
                      ),
                      boxShadow: _isSearchFocused
                          ? [
                              BoxShadow(
                                color: palette.accent.withValues(alpha: 0.24),
                                blurRadius: 14,
                                spreadRadius: 0.5,
                                offset: const Offset(0, 2),
                              ),
                            ]
                          : _isSearchHovered
                          ? [
                              BoxShadow(
                                color: palette.accent.withValues(alpha: 0.09),
                                blurRadius: 9,
                                offset: const Offset(0, 2),
                              ),
                            ]
                          : const [],
                    ),
                    child: Row(
                      children: [
                        const SizedBox(width: 12),
                        Icon(
                          Icons.search_rounded,
                          size: 18,
                          color: _isSearchFocused
                              ? palette.accent
                              : palette.textSecondary,
                        ),
                        const SizedBox(width: 10),
                        Expanded(
                          child: TextField(
                            controller: _searchCtrl,
                            focusNode: _searchFocusNode,
                            cursorColor: palette.accent,
                            style: TextStyle(color: palette.text, fontSize: 13),
                            onSubmitted: _submitGlobalSearch,
                            onChanged: (val) {
                              ref
                                  .read(navigationProvider.notifier)
                                  .setSection(NavSection.mail);
                              final mailNotifier = ref.read(
                                mailProvider.notifier,
                              );
                              if (mailState.isComposeOpen) {
                                mailNotifier.closeCompose();
                              }
                              if (mailState.isAdvancedSearchOpen) {
                                mailNotifier.closeAdvancedSearch();
                              }
                              mailNotifier.setSearchQuery(val);
                            },
                            decoration: InputDecoration(
                              hintText: 'Search your mail',
                              hintStyle: TextStyle(
                                color: palette.textSecondary,
                                fontSize: 13,
                              ),
                              filled: false,
                              fillColor: Colors.transparent,
                              border: InputBorder.none,
                              isDense: true,
                              contentPadding: EdgeInsets.zero,
                            ),
                          ),
                        ),
                        if (_searchCtrl.text.isNotEmpty ||
                            mailState.isSearchResultsActive)
                          _HeaderSearchIconButton(
                            icon: Icons.close_rounded,
                            tooltip: 'Clear search',
                            color: palette.textSecondary,
                            palette: palette,
                            onPressed: () {
                              _searchCtrl.clear();
                              ref
                                  .read(mailProvider.notifier)
                                  .clearSearchResults();
                            },
                          ),
                        _HeaderSearchIconButton(
                          icon: Icons.storage_rounded,
                          tooltip: _useSearchIndex
                              ? 'Indexed full-text search is on. Press Enter to search all local mail.'
                              : 'Indexed full-text search is off. Press Enter to use a broad match.',
                          color: _useSearchIndex
                              ? palette.accent
                              : palette.textSecondary,
                          palette: palette,
                          selected: _useSearchIndex,
                          onPressed: () => setState(
                            () => _useSearchIndex = !_useSearchIndex,
                          ),
                        ),
                        _HeaderSearchIconButton(
                          icon: Icons.tune_rounded,
                          tooltip: 'Advanced Search Options',
                          color: palette.textSecondary,
                          palette: palette,
                          onPressed: () {
                            ref
                                .read(navigationProvider.notifier)
                                .setSection(NavSection.mail);
                            ref
                                .read(mailProvider.notifier)
                                .openAdvancedSearch();
                          },
                        ),
                        const SizedBox(width: 4),
                        Container(
                          margin: const EdgeInsets.only(right: 10),
                          padding: const EdgeInsets.symmetric(
                            horizontal: 6,
                            vertical: 3,
                          ),
                          decoration: BoxDecoration(
                            color: palette.soft,
                            borderRadius: BorderRadius.circular(5),
                            border: Border.all(
                              color: palette.border,
                              width: 1.0,
                            ),
                          ),
                          child: Text(
                            'Ctrl K',
                            style: TextStyle(
                              color: palette.textSecondary,
                              fontSize: 10.5,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),

          const SizedBox(width: 14),

          // Right Utility Icons
          Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              // Sync / Send-Receive Button
              _HeaderIconButton(
                icon: Icons.sync_rounded,
                tooltip: 'Check mail and sync (F9)',
                isLoading: mailState.isSyncing,
                onTap: () {
                  ref.read(mailProvider.notifier).triggerSendReceive();
                },
              ),

              const SizedBox(width: 6),

              // Split View / Reading Pane Toggle
              _HeaderIconButton(
                icon: Icons.view_sidebar_outlined,
                tooltip: 'Toggle reading pane',
                onTap: () {
                  ref.read(mailProvider.notifier).toggleReadingPane();
                },
              ),

              const SizedBox(width: 6),

              // Notification Bell
              _HeaderIconButton(
                icon: Icons.notifications_none_rounded,
                tooltip: 'Notifications',
                onTap: () {
                  ScaffoldMessenger.of(context).showSnackBar(
                    const SnackBar(
                      content: Text('All notifications caught up.'),
                      duration: Duration(seconds: 2),
                    ),
                  );
                },
              ),

              const SizedBox(width: 12),

              // User Profile Avatar Circle (Dynamic Initials & Account Switcher)
              Tooltip(
                message: mailState.activeAccount.isValid
                    ? '${mailState.activeAccount.displayName}\n${mailState.activeAccount.emailAddress}'
                    : 'No account connected · Click to add account',
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    onTap: () {
                      _showAccountSwitcher(context, ref, palette);
                    },
                    child: Container(
                      width: 34,
                      height: 34,
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        color: palette.soft,
                        border: Border.all(color: palette.border, width: 1.0),
                      ),
                      alignment: Alignment.center,
                      child: Text(
                        mailState.activeAccount.initials,
                        style: TextStyle(
                          color: palette.isDark ? Colors.white : palette.accent,
                          fontSize: 12,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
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

  void _showAccountSwitcher(
    BuildContext context,
    WidgetRef ref,
    CelestialThemePalette palette,
  ) {
    final mailState = ref.read(mailProvider);
    showDialog(
      context: context,
      barrierColor: Colors.black.withValues(alpha: 0.4),
      builder: (ctx) {
        return Dialog(
          backgroundColor: Colors.transparent,
          alignment: Alignment.topRight,
          insetPadding: const EdgeInsets.only(top: 88, right: 16),
          child: Container(
            width: 300,
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: palette.content,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: palette.border),
              boxShadow: [
                BoxShadow(
                  color: Colors.black.withValues(alpha: 0.3),
                  blurRadius: 16,
                  offset: const Offset(0, 8),
                ),
              ],
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 8,
                    vertical: 4,
                  ),
                  child: Text(
                    'SWITCH ACCOUNT',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 10,
                      fontWeight: FontWeight.w700,
                      letterSpacing: 1.0,
                    ),
                  ),
                ),
                const SizedBox(height: 4),
                if (mailState.accounts.isEmpty)
                  Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 8,
                      vertical: 8,
                    ),
                    child: Text(
                      'No accounts connected yet',
                      style: TextStyle(
                        color: palette.muted,
                        fontSize: 12,
                        fontStyle: FontStyle.italic,
                      ),
                    ),
                  ),
                ...mailState.accounts.map((acc) {
                  final isCurrent = acc.id == mailState.activeAccount.id;
                  return InkWell(
                    borderRadius: BorderRadius.circular(8),
                    onTap: () {
                      ref.read(mailProvider.notifier).setActiveAccount(acc);
                      Navigator.pop(ctx);
                    },
                    child: Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 8,
                      ),
                      decoration: BoxDecoration(
                        color: isCurrent
                            ? palette.selectedNav
                            : Colors.transparent,
                        borderRadius: BorderRadius.circular(8),
                      ),
                      child: Row(
                        children: [
                          CircleAvatar(
                            radius: 14,
                            backgroundColor: palette.accent.withValues(
                              alpha: 0.2,
                            ),
                            child: Text(
                              acc.initials,
                              style: TextStyle(
                                color: palette.accent,
                                fontSize: 11,
                                fontWeight: FontWeight.bold,
                              ),
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  acc.displayName,
                                  style: TextStyle(
                                    color: isCurrent
                                        ? Colors.white
                                        : palette.text,
                                    fontSize: 12.5,
                                    fontWeight: isCurrent
                                        ? FontWeight.w600
                                        : FontWeight.w400,
                                  ),
                                ),
                                Text(
                                  acc.emailAddress,
                                  style: TextStyle(
                                    color: palette.muted,
                                    fontSize: 11,
                                  ),
                                  overflow: TextOverflow.ellipsis,
                                ),
                              ],
                            ),
                          ),
                          if (isCurrent)
                            Icon(
                              Icons.check_rounded,
                              size: 16,
                              color: palette.accent,
                            ),
                        ],
                      ),
                    ),
                  );
                }),
                const Divider(height: 16),
                InkWell(
                  borderRadius: BorderRadius.circular(8),
                  onTap: () {
                    Navigator.pop(ctx);
                    ref.read(navigationProvider.notifier).openSettings();
                  },
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 9,
                    ),
                    child: Row(
                      children: [
                        Icon(
                          Icons.settings_outlined,
                          size: 16,
                          color: palette.muted,
                        ),
                        const SizedBox(width: 8),
                        Text(
                          'Settings',
                          style: TextStyle(color: palette.text, fontSize: 12.5),
                        ),
                      ],
                    ),
                  ),
                ),
                InkWell(
                  borderRadius: BorderRadius.circular(8),
                  onTap: () {
                    Navigator.pop(ctx);
                    showDialog(
                      context: context,
                      barrierColor: Colors.black.withValues(alpha: 0.65),
                      builder: (c) => const AddAccountDialog(),
                    );
                  },
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 8,
                    ),
                    child: Row(
                      children: [
                        Icon(
                          Icons.add_rounded,
                          size: 16,
                          color: palette.accent,
                        ),
                        const SizedBox(width: 8),
                        Text(
                          'Add another account...',
                          style: TextStyle(
                            color: palette.accent,
                            fontSize: 12.5,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

class _HeaderIconButton extends StatefulWidget {
  final IconData icon;
  final String tooltip;
  final VoidCallback onTap;
  final bool isLoading;

  const _HeaderIconButton({
    required this.icon,
    required this.tooltip,
    required this.onTap,
    this.isLoading = false,
  });

  @override
  State<_HeaderIconButton> createState() => _HeaderIconButtonState();
}

class _HeaderIconButtonState extends State<_HeaderIconButton> {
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
          onTap: widget.isLoading ? null : widget.onTap,
          child: Container(
            width: 34,
            height: 34,
            decoration: BoxDecoration(
              color: _isHovered ? palette.hover : Colors.transparent,
              borderRadius: BorderRadius.circular(8),
            ),
            alignment: Alignment.center,
            child: widget.isLoading
                ? SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(
                      strokeWidth: 2,
                      color: palette.accent,
                    ),
                  )
                : Icon(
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

class _HeaderSearchIconButton extends StatelessWidget {
  final IconData icon;
  final String tooltip;
  final Color color;
  final CelestialThemePalette palette;
  final VoidCallback onPressed;
  final bool selected;

  const _HeaderSearchIconButton({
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
      icon: Icon(icon, size: 16),
      visualDensity: VisualDensity.compact,
      style: IconButton.styleFrom(
        foregroundColor: color,
        backgroundColor: selected
            ? palette.accent.withValues(alpha: 0.14)
            : Colors.transparent,
        hoverColor: palette.hover.withValues(alpha: 0.88),
        focusColor: palette.accent.withValues(alpha: 0.22),
        padding: EdgeInsets.zero,
        minimumSize: const Size(30, 30),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(7)),
      ),
    );
  }
}
