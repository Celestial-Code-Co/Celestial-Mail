import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:window_manager/window_manager.dart';

import '../theme/celestial_colors.dart';
import '../theme/theme_provider.dart';
import 'celestial_components.dart';
import 'celestial_popup.dart';
import '../../features/mail/mail_provider.dart';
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

    return LayoutBuilder(
      builder: (context, constraints) => Container(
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

          // Right: Privacy & Security Guarantee text (hidden when window is temporarily narrow)
          if (constraints.maxWidth >= 640)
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
          height: 46,
          color: bg,
          alignment: Alignment.center,
          child: Icon(widget.icon, size: widget.iconSize, color: iconColor),
        ),
      ),
    );
  }
}

/// Unified compact 46px desktop header consolidating window dragging, compact brand icon,
/// primary wide search bar (Ctrl+K), sync/layout/filter/notification actions, and native
/// Windows minimize/maximize/close controls into one row (saving ~42px vertical height).
class ActionHeaderBar extends ConsumerStatefulWidget {
  const ActionHeaderBar({super.key});

  @override
  ConsumerState<ActionHeaderBar> createState() => _ActionHeaderBarState();
}

class _ActionHeaderBarState extends ConsumerState<ActionHeaderBar> {
  final TextEditingController _searchCtrl = TextEditingController();
  final FocusNode _searchFocusNode = FocusNode();
  bool _useSearchIndex = true;
  bool _isMaximized = false;

  @override
  void initState() {
    super.initState();
    try {
      final window = WindowManager.instance.getCurrent();
      if (window != null) {
        _isMaximized = window.isMaximized;
      }
    } catch (_) {}
  }

  @override
  void dispose() {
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

    final themeSettings = ref.watch(themeSettingsProvider);
    final headerBg = themeSettings.panelColor(
      palette,
      palette.page,
      showWallpaperInArea: true,
    );
    return Container(
      height: 46,
      padding: const EdgeInsets.only(left: 14),
      decoration: BoxDecoration(
        color: headerBg,
        border: Border(bottom: BorderSide(color: palette.border, width: 1.0)),
      ),
      child: Row(
        children: [
          // Single app logo & branding consolidated into the top application header
          DragToMoveArea(
            child: Padding(
              padding: const EdgeInsets.only(right: 14),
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
                      letterSpacing: 1.4,
                    ),
                  ),
                  const SizedBox(width: 4),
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
          ),

          // Primary Search your mail input field with Ctrl K badge (includes single unified filter trigger)
          Expanded(
            child: Align(
              alignment: Alignment.centerLeft,
              child: CelestialSearchBar(
                controller: _searchCtrl,
                focusNode: _searchFocusNode,
                useSearchIndex: _useSearchIndex,
                showShortcutBadge: false,
                showClearButton:
                    _searchCtrl.text.isNotEmpty ||
                    mailState.isSearchResultsActive,
                onSubmitted: _submitGlobalSearch,
                onChanged: (val) {
                  ref
                      .read(navigationProvider.notifier)
                      .setSection(NavSection.mail);
                  final mailNotifier = ref.read(mailProvider.notifier);
                  if (mailState.isComposeOpen) {
                    mailNotifier.closeCompose();
                  }
                  if (mailState.isAdvancedSearchOpen) {
                    mailNotifier.closeAdvancedSearch();
                  }
                  mailNotifier.setSearchQuery(val);
                },
                onClear: () {
                  _searchCtrl.clear();
                  ref.read(mailProvider.notifier).clearSearchResults();
                },
                onToggleSearchIndex: () =>
                    setState(() => _useSearchIndex = !_useSearchIndex),
                onOpenAdvancedSearch: () {
                  ref
                      .read(navigationProvider.notifier)
                      .setSection(NavSection.mail);
                  ref.read(mailProvider.notifier).openAdvancedSearch();
                },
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

              const SizedBox(width: 4),

              // Reading Pane Layout Switcher (Right / Bottom / Hidden)
              Builder(
                builder: (btnCtx) => _HeaderIconButton(
                  icon: !mailState.isReadingPaneVisible ||
                          mailState.readingPaneLayout == 'Hidden'
                      ? Icons.view_stream_outlined
                      : (mailState.readingPaneLayout == 'Bottom'
                            ? Icons.view_agenda_outlined
                            : Icons.view_sidebar_outlined),
                  tooltip: 'Reading pane layout',
                  onTap: () async {
                    final box = btnCtx.findRenderObject() as RenderBox?;
                    final pos = box != null
                        ? box.localToGlobal(Offset(0, box.size.height + 4))
                        : Offset.zero;
                    final layout = await showCelestialContextMenu<String>(
                      context: btnCtx,
                      position: pos,
                      minWidth: 188,
                      items: const [
                        CelestialMenuItem(
                          value: 'Right',
                          label: 'Split right',
                          icon: Icons.view_sidebar_outlined,
                        ),
                        CelestialMenuItem(
                          value: 'Bottom',
                          label: 'Split bottom',
                          icon: Icons.view_agenda_outlined,
                        ),
                        CelestialMenuItem(
                          value: 'Hidden',
                          label: 'Hide reading pane',
                          icon: Icons.web_asset_off_outlined,
                        ),
                      ],
                    );
                    if (layout != null && mounted) {
                      ref
                          .read(mailProvider.notifier)
                          .setReadingPaneLayout(layout);
                    }
                  },
                ),
              ),

              const SizedBox(width: 4),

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

              const SizedBox(width: 6),
              Container(
                width: 1,
                height: 18,
                color: palette.border,
              ),

              // Native Windows Window Controls (Minimize, Maximize/Restore, Close)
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
        ],
      ),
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
