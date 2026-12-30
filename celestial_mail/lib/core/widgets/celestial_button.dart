import 'package:material_ui/material_ui.dart';
import '../theme/celestial_colors.dart';

enum CelestialButtonStyle {
  primary,
  secondary,
  glass,
  danger,
  ghost,
}

class CelestialButton extends StatefulWidget {
  final VoidCallback? onPressed;
  final Widget? icon;
  final String label;
  final CelestialButtonStyle style;
  final double height;
  final EdgeInsetsGeometry? padding;
  final bool isSelected;
  final String? tooltip;

  const CelestialButton({
    super.key,
    required this.onPressed,
    required this.label,
    this.icon,
    this.style = CelestialButtonStyle.secondary,
    this.height = 36.0,
    this.padding,
    this.isSelected = false,
    this.tooltip,
  });

  @override
  State<CelestialButton> createState() => _CelestialButtonState();
}

class _CelestialButtonState extends State<CelestialButton> {
  bool _isHovered = false;
  bool _isPressed = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final isEnabled = widget.onPressed != null;

    Color backgroundColor;
    Color foregroundColor;
    Border? border;

    switch (widget.style) {
      case CelestialButtonStyle.primary:
        if (!isEnabled) {
          backgroundColor = palette.line.withValues(alpha: 0.3);
          foregroundColor = palette.muted;
        } else if (_isPressed) {
          backgroundColor = palette.isDark
              ? CelestialColors.darkAccent.withValues(alpha: 0.7)
              : CelestialColors.lightAccentHover;
          foregroundColor = palette.actionText;
        } else if (_isHovered) {
          backgroundColor = palette.isDark
              ? CelestialColors.darkAccentHover
              : CelestialColors.lightAccentHover;
          foregroundColor = palette.actionText;
        } else {
          backgroundColor = palette.accent;
          foregroundColor = palette.actionText;
        }
        break;

      case CelestialButtonStyle.danger:
        backgroundColor = _isHovered ? palette.danger.withValues(alpha: 0.9) : palette.danger;
        foregroundColor = Colors.white;
        break;

      case CelestialButtonStyle.glass:
      case CelestialButtonStyle.secondary:
        if (widget.isSelected) {
          backgroundColor = palette.selectedNav;
          foregroundColor = palette.text;
          border = Border.all(color: palette.accent.withValues(alpha: 0.5));
        } else if (_isHovered) {
          backgroundColor = palette.hover;
          foregroundColor = palette.text;
          border = Border.all(color: palette.border);
        } else {
          backgroundColor = palette.glassTint.withValues(alpha: 0.5);
          foregroundColor = palette.text;
          border = Border.all(color: palette.border.withValues(alpha: 0.5));
        }
        break;

      case CelestialButtonStyle.ghost:
        if (widget.isSelected) {
          backgroundColor = palette.selectedNav;
          foregroundColor = palette.accent;
        } else if (_isHovered) {
          backgroundColor = palette.hover;
          foregroundColor = palette.text;
        } else {
          backgroundColor = Colors.transparent;
          foregroundColor = palette.muted;
        }
        break;
    }

    Widget content = AnimatedContainer(
      duration: const Duration(milliseconds: 150),
      height: widget.height,
      padding: widget.padding ?? const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
      decoration: BoxDecoration(
        color: backgroundColor,
        borderRadius: BorderRadius.circular(10),
        border: border,
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          if (widget.icon != null) ...[
            widget.icon!,
            const SizedBox(width: 8),
          ],
          Text(
            widget.label,
            style: TextStyle(
              color: foregroundColor,
              fontSize: 13,
              fontWeight: widget.style == CelestialButtonStyle.primary || widget.isSelected
                  ? FontWeight.w600
                  : FontWeight.w500,
            ),
          ),
        ],
      ),
    );

    if (widget.tooltip != null) {
      content = Tooltip(
        message: widget.tooltip!,
        child: content,
      );
    }

    return MouseRegion(
      cursor: isEnabled ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTapDown: (_) => setState(() => _isPressed = true),
        onTapUp: (_) => setState(() => _isPressed = false),
        onTapCancel: () => setState(() => _isPressed = false),
        onTap: widget.onPressed,
        child: content,
      ),
    );
  }
}

