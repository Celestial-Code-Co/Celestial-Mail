import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import '../theme/celestial_colors.dart';
import '../theme/celestial_motion.dart';

class CelestialDropdownOption<T> {
  final T value;
  final String label;
  final String? subtitle;
  final IconData? icon;

  const CelestialDropdownOption({
    required this.value,
    required this.label,
    this.subtitle,
    this.icon,
  });
}

class CelestialMenuItem<T> {
  final T? value;
  final String label;
  final IconData? icon;
  final String? shortcut;
  final bool isDestructive;
  final bool enabled;
  final bool isDivider;

  const CelestialMenuItem({
    required this.value,
    required this.label,
    this.icon,
    this.shortcut,
    this.isDestructive = false,
    this.enabled = true,
  }) : isDivider = false;

  const CelestialMenuItem.divider()
      : value = null,
        label = '',
        icon = null,
        shortcut = null,
        isDestructive = false,
        enabled = false,
        isDivider = true;
}

/// Reusable themed floating dropdown matching Light, Dark, and pure AMOLED palettes.
/// Supports viewport-clamped placement, click-outside dismissal, keyboard navigation,
/// Enter/Space selection, Escape dismissal, and reduced-motion-safe animations.
class CelestialDropdown<T> extends StatefulWidget {
  final T value;
  final List<CelestialDropdownOption<T>> options;
  final ValueChanged<T> onChanged;
  final String? placeholder;
  final bool expanded;
  final double height;
  final double minMenuWidth;
  final bool enabled;

  const CelestialDropdown({
    super.key,
    required this.value,
    required this.options,
    required this.onChanged,
    this.placeholder,
    this.expanded = false,
    this.height = 34,
    this.minMenuWidth = 176,
    this.enabled = true,
  });

  @override
  State<CelestialDropdown<T>> createState() => _CelestialDropdownState<T>();
}

class _CelestialDropdownState<T> extends State<CelestialDropdown<T>> {
  final FocusNode _triggerFocus = FocusNode();
  bool _hovered = false;
  bool _isOpen = false;

  @override
  void dispose() {
    _triggerFocus.dispose();
    super.dispose();
  }

  CelestialDropdownOption<T>? get _selectedOption {
    for (final opt in widget.options) {
      if (opt.value == widget.value) return opt;
    }
    return widget.options.isNotEmpty ? widget.options.first : null;
  }

  Future<void> _openMenu() async {
    if (!widget.enabled || widget.options.isEmpty || _isOpen) return;
    final box = context.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize) return;
    final topLeft = box.localToGlobal(Offset.zero);
    final triggerRect = topLeft & box.size;
    setState(() => _isOpen = true);
    final selected = await _showFloatingPanel<T>(
      context: context,
      anchorRect: triggerRect,
      minWidth: math.max(widget.minMenuWidth, triggerRect.width),
      initialSelectedIndex: widget.options.indexWhere(
        (o) => o.value == widget.value,
      ),
      items: [
        for (final opt in widget.options)
          CelestialMenuItem<T>(
            value: opt.value,
            label: opt.label,
            icon: opt.icon,
          ),
      ],
      selectedValue: widget.value,
      showCheckmark: true,
    );
    if (!mounted) return;
    setState(() => _isOpen = false);
    if (selected != null && selected != widget.value) {
      widget.onChanged(selected);
    }
    _triggerFocus.requestFocus();
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final selected = _selectedOption;
    final duration = CelestialMotion.resolve(context, CelestialMotion.fast);

    final bgColor = palette.isAmoled
        ? (_isOpen || _hovered ? const Color(0xFF141418) : const Color(0xFF0A0A0C))
        : (_isOpen || _hovered ? palette.hover : palette.soft);
    final borderColor = _isOpen
        ? palette.accent.withValues(alpha: 0.7)
        : (_hovered ? palette.accent.withValues(alpha: 0.4) : palette.border);

    return Focus(
      focusNode: _triggerFocus,
      onKeyEvent: (_, event) {
        if (event is KeyDownEvent &&
            (event.logicalKey == LogicalKeyboardKey.enter ||
                event.logicalKey == LogicalKeyboardKey.space ||
                event.logicalKey == LogicalKeyboardKey.arrowDown)) {
          _openMenu();
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: MouseRegion(
        cursor: widget.enabled
            ? SystemMouseCursors.click
            : SystemMouseCursors.basic,
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: _openMenu,
          child: AnimatedContainer(
            duration: duration,
            curve: CelestialMotion.enter,
            height: widget.height,
            width: widget.expanded ? double.infinity : null,
            padding: const EdgeInsets.symmetric(horizontal: 11),
            decoration: BoxDecoration(
              color: bgColor,
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: borderColor, width: 0.9),
            ),
            child: Row(
              mainAxisSize: widget.expanded
                  ? MainAxisSize.max
                  : MainAxisSize.min,
              children: [
                if (selected?.icon != null) ...[
                  Icon(selected!.icon, size: 15, color: palette.textSecondary),
                  const SizedBox(width: 7),
                ],
                if (widget.expanded)
                  Expanded(
                    child: Text(
                      selected?.label ?? widget.placeholder ?? 'Select…',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: widget.enabled ? palette.text : palette.muted,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  )
                else
                  ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 260),
                    child: Text(
                      selected?.label ?? widget.placeholder ?? 'Select…',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        color: widget.enabled ? palette.text : palette.muted,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                const SizedBox(width: 8),
                AnimatedRotation(
                  turns: _isOpen ? 0.5 : 0.0,
                  duration: duration,
                  curve: CelestialMotion.enter,
                  child: Icon(
                    Icons.keyboard_arrow_down_rounded,
                    size: 16,
                    color: _isOpen ? palette.accent : palette.muted,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Shows a themed floating context menu at [position], clamped strictly inside the window.
Future<T?> showCelestialContextMenu<T>({
  required BuildContext context,
  required Offset position,
  required List<CelestialMenuItem<T>> items,
  double minWidth = 196,
}) {
  return _showFloatingPanel<T>(
    context: context,
    anchorRect: Rect.fromLTWH(position.dx, position.dy, 0, 0),
    minWidth: minWidth,
    items: items,
    initialSelectedIndex: -1,
    showCheckmark: false,
  );
}

Future<T?> _showFloatingPanel<T>({
  required BuildContext context,
  required Rect anchorRect,
  required List<CelestialMenuItem<T>> items,
  required double minWidth,
  required int initialSelectedIndex,
  T? selectedValue,
  required bool showCheckmark,
}) {
  final duration = CelestialMotion.resolve(context, CelestialMotion.overlay);
  return showGeneralDialog<T>(
    context: context,
    barrierDismissible: true,
    barrierLabel: 'Dismiss menu',
    barrierColor: Colors.transparent,
    transitionDuration: duration,
    pageBuilder: (dialogCtx, animation, _) {
      return _FloatingMenuPanel<T>(
        anchorRect: anchorRect,
        items: items,
        minWidth: minWidth,
        animation: animation,
        initialSelectedIndex: initialSelectedIndex,
        selectedValue: selectedValue,
        showCheckmark: showCheckmark,
      );
    },
  );
}

class _FloatingMenuPanel<T> extends StatefulWidget {
  final Rect anchorRect;
  final List<CelestialMenuItem<T>> items;
  final double minWidth;
  final Animation<double> animation;
  final int initialSelectedIndex;
  final T? selectedValue;
  final bool showCheckmark;

  const _FloatingMenuPanel({
    required this.anchorRect,
    required this.items,
    required this.minWidth,
    required this.animation,
    required this.initialSelectedIndex,
    required this.selectedValue,
    required this.showCheckmark,
  });

  @override
  State<_FloatingMenuPanel<T>> createState() => _FloatingMenuPanelState<T>();
}

class _FloatingMenuPanelState<T> extends State<_FloatingMenuPanel<T>> {
  final FocusNode _focusNode = FocusNode();
  late int _focusedIndex;

  @override
  void initState() {
    super.initState();
    _focusedIndex = _resolveInitialFocus();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focusNode.requestFocus();
    });
  }

  @override
  void dispose() {
    _focusNode.dispose();
    super.dispose();
  }

  int _resolveInitialFocus() {
    if (widget.initialSelectedIndex >= 0 &&
        widget.initialSelectedIndex < widget.items.length &&
        _isSelectable(widget.items[widget.initialSelectedIndex])) {
      return widget.initialSelectedIndex;
    }
    for (var i = 0; i < widget.items.length; i++) {
      if (_isSelectable(widget.items[i])) return i;
    }
    return -1;
  }

  bool _isSelectable(CelestialMenuItem<T> item) =>
      !item.isDivider && item.enabled;

  void _moveFocus(int delta) {
    if (widget.items.isEmpty) return;
    final len = widget.items.length;
    var idx = _focusedIndex < 0 ? (delta > 0 ? -1 : 0) : _focusedIndex;
    for (var step = 0; step < len; step++) {
      idx = (idx + delta + len) % len;
      if (_isSelectable(widget.items[idx])) {
        setState(() => _focusedIndex = idx);
        return;
      }
    }
  }

  void _jumpEdge({required bool end}) {
    if (end) {
      for (var i = widget.items.length - 1; i >= 0; i--) {
        if (_isSelectable(widget.items[i])) {
          setState(() => _focusedIndex = i);
          return;
        }
      }
    } else {
      for (var i = 0; i < widget.items.length; i++) {
        if (_isSelectable(widget.items[i])) {
          setState(() => _focusedIndex = i);
          return;
        }
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final media = MediaQuery.sizeOf(context);
    const pad = 8.0;

    final panelBg = palette.isAmoled
        ? const Color(0xFF0A0A0D)
        : palette.content;
    final borderColor = palette.isAmoled
        ? const Color(0xFF26262E)
        : palette.border;

    double estHeight = 12.0;
    for (final item in widget.items) {
      estHeight += item.isDivider ? 9.0 : 34.0;
    }
    final maxMenuHeight = math.max(120.0, media.height - pad * 2);
    final effectiveHeight = math.min(estHeight, maxMenuHeight);
    final effectiveWidth = math.min(
      math.max(widget.minWidth, 176.0),
      math.max(160.0, media.width - pad * 2),
    );

    double left = widget.anchorRect.left;
    if (left + effectiveWidth + pad > media.width) {
      left = media.width - effectiveWidth - pad;
    }
    if (left < pad) left = pad;

    final preferredTop = widget.anchorRect.height > 0
        ? widget.anchorRect.bottom + 5
        : widget.anchorRect.top;
    double top = preferredTop;
    if (top + effectiveHeight + pad > media.height) {
      final above = widget.anchorRect.height > 0
          ? widget.anchorRect.top - effectiveHeight - 5
          : media.height - effectiveHeight - pad;
      top = above >= pad ? above : media.height - effectiveHeight - pad;
    }
    if (top < pad) top = pad;

    final curved = CurvedAnimation(
      parent: widget.animation,
      curve: CelestialMotion.enter,
      reverseCurve: CelestialMotion.exit,
    );

    return Material(
      type: MaterialType.transparency,
      child: Focus(
        focusNode: _focusNode,
        autofocus: true,
        onKeyEvent: (_, event) {
          if (event is! KeyDownEvent) return KeyEventResult.ignored;
          if (event.logicalKey == LogicalKeyboardKey.escape) {
            Navigator.of(context).pop();
            return KeyEventResult.handled;
          }
          if (event.logicalKey == LogicalKeyboardKey.arrowDown) {
            _moveFocus(1);
            return KeyEventResult.handled;
          }
          if (event.logicalKey == LogicalKeyboardKey.arrowUp) {
            _moveFocus(-1);
            return KeyEventResult.handled;
          }
          if (event.logicalKey == LogicalKeyboardKey.home) {
            _jumpEdge(end: false);
            return KeyEventResult.handled;
          }
          if (event.logicalKey == LogicalKeyboardKey.end) {
            _jumpEdge(end: true);
            return KeyEventResult.handled;
          }
          if (event.logicalKey == LogicalKeyboardKey.enter ||
              event.logicalKey == LogicalKeyboardKey.space) {
            if (_focusedIndex >= 0 &&
                _focusedIndex < widget.items.length &&
                _isSelectable(widget.items[_focusedIndex])) {
              Navigator.of(context).pop(widget.items[_focusedIndex].value);
            }
            return KeyEventResult.handled;
          }
          return KeyEventResult.ignored;
        },
        child: Stack(
          children: [
            Positioned.fill(
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: () => Navigator.of(context).pop(),
                onSecondaryTap: () => Navigator.of(context).pop(),
                child: const SizedBox.expand(),
              ),
            ),
            Positioned(
              left: left,
              top: top,
              child: FadeTransition(
                opacity: curved,
                child: ScaleTransition(
                  scale: Tween<double>(begin: 0.96, end: 1.0).animate(curved),
                  alignment: Alignment.topLeft,
                  child: Container(
                    width: effectiveWidth,
                    constraints: BoxConstraints(maxHeight: maxMenuHeight),
                    padding: const EdgeInsets.symmetric(vertical: 6, horizontal: 6),
                    decoration: BoxDecoration(
                      color: panelBg,
                      borderRadius: BorderRadius.circular(12),
                      border: Border.all(color: borderColor, width: 1.0),
                      boxShadow: palette.isAmoled
                          ? const []
                          : [
                              BoxShadow(
                                color: Colors.black.withValues(
                                  alpha: palette.isDark ? 0.45 : 0.14,
                                ),
                                blurRadius: 22,
                                offset: const Offset(0, 8),
                              ),
                            ],
                    ),
                    child: SingleChildScrollView(
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          for (var i = 0; i < widget.items.length; i++)
                            _buildItem(context, palette, i, widget.items[i]),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildItem(
    BuildContext context,
    CelestialThemePalette palette,
    int index,
    CelestialMenuItem<T> item,
  ) {
    if (item.isDivider) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 4, horizontal: 6),
        child: Divider(height: 1, thickness: 1, color: palette.border),
      );
    }

    final isFocused = _focusedIndex == index;
    final isSelected =
        widget.showCheckmark && item.value == widget.selectedValue;
    final textColor = !item.enabled
        ? palette.muted
        : (item.isDestructive
            ? palette.danger
            : (isSelected ? palette.accent : palette.text));
    final iconColor = !item.enabled
        ? palette.muted.withValues(alpha: 0.6)
        : (item.isDestructive
            ? palette.danger
            : (isSelected ? palette.accent : palette.textSecondary));

    final bgColor = isFocused && item.enabled
        ? (item.isDestructive
            ? palette.danger.withValues(alpha: 0.12)
            : (palette.isAmoled
                ? const Color(0xFF17181E)
                : palette.hover))
        : (isSelected
            ? palette.accent.withValues(alpha: 0.10)
            : Colors.transparent);

    return MouseRegion(
      cursor: item.enabled
          ? SystemMouseCursors.click
          : SystemMouseCursors.basic,
      onEnter: (_) {
        if (item.enabled && _focusedIndex != index) {
          setState(() => _focusedIndex = index);
        }
      },
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: item.enabled
            ? () => Navigator.of(context).pop(item.value)
            : null,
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
              if (item.icon != null) ...[
                Icon(item.icon, size: 15, color: iconColor),
                const SizedBox(width: 9),
              ],
              Expanded(
                child: Text(
                  item.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: textColor,
                    fontSize: 12.5,
                    fontWeight: isSelected ? FontWeight.w600 : FontWeight.w400,
                  ),
                ),
              ),
              if (item.shortcut != null && item.shortcut!.isNotEmpty) ...[
                const SizedBox(width: 10),
                Text(
                  item.shortcut!,
                  style: TextStyle(color: palette.muted, fontSize: 10.5),
                ),
              ],
              if (isSelected) ...[
                const SizedBox(width: 8),
                Icon(Icons.check_rounded, size: 14, color: palette.accent),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
