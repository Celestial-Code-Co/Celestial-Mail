import 'package:material_ui/material_ui.dart';

/// Shared motion tokens and reduced-motion-aware helpers for CELESTIAL Mail.
/// Keep transitions crisp, subtle, and desktop-appropriate with zero excessive bouncing.
class CelestialMotion {
  static const Duration fast = Duration(milliseconds: 120);
  static const Duration normal = Duration(milliseconds: 180);
  static const Duration slow = Duration(milliseconds: 260);
  static const Duration theme = Duration(milliseconds: 220);
  static const Duration overlay = Duration(milliseconds: 160);

  static const Curve enter = Curves.easeOutCubic;
  static const Curve exit = Curves.easeInCubic;
  static const Curve standard = Curves.easeInOutCubic;
  static const Curve emphasis = Curves.easeOutQuart;

  static bool reduceMotion(BuildContext context) {
    return MediaQuery.maybeDisableAnimationsOf(context) ?? false;
  }

  static Duration resolve(BuildContext context, Duration base) {
    return reduceMotion(context) ? Duration.zero : base;
  }
}

/// Subtle desktop hover/press scale + ink feedback wrapper without extra rebuilds.
class CelestialPressable extends StatefulWidget {
  final Widget child;
  final VoidCallback? onTap;
  final VoidCallback? onSecondaryTapDownCallback;
  final GestureTapDownCallback? onSecondaryTapDown;
  final BorderRadius? borderRadius;
  final Color? hoverColor;
  final Color? pressedColor;
  final double pressScale;
  final MouseCursor cursor;
  final String? tooltip;

  const CelestialPressable({
    super.key,
    required this.child,
    this.onTap,
    this.onSecondaryTapDownCallback,
    this.onSecondaryTapDown,
    this.borderRadius,
    this.hoverColor,
    this.pressedColor,
    this.pressScale = 0.985,
    this.cursor = SystemMouseCursors.click,
    this.tooltip,
  });

  @override
  State<CelestialPressable> createState() => _CelestialPressableState();
}

class _CelestialPressableState extends State<CelestialPressable> {
  bool _hovered = false;
  bool _pressed = false;

  @override
  Widget build(BuildContext context) {
    final radius = widget.borderRadius ?? BorderRadius.circular(8);
    final duration = CelestialMotion.resolve(context, CelestialMotion.fast);

    Widget content = MouseRegion(
      cursor: widget.onTap != null ? widget.cursor : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() {
        _hovered = false;
        _pressed = false;
      }),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onTap,
        onTapDown: widget.onTap != null
            ? (_) => setState(() => _pressed = true)
            : null,
        onTapUp: widget.onTap != null
            ? (_) => setState(() => _pressed = false)
            : null,
        onTapCancel: widget.onTap != null
            ? () => setState(() => _pressed = false)
            : null,
        onSecondaryTapDown: widget.onSecondaryTapDown,
        child: AnimatedScale(
          scale: _pressed && !CelestialMotion.reduceMotion(context)
              ? widget.pressScale
              : 1.0,
          duration: duration,
          curve: CelestialMotion.enter,
          child: AnimatedContainer(
            duration: duration,
            curve: CelestialMotion.enter,
            decoration: BoxDecoration(
              borderRadius: radius,
              color: _pressed
                  ? (widget.pressedColor ?? widget.hoverColor)
                  : (_hovered ? widget.hoverColor : null),
            ),
            child: widget.child,
          ),
        ),
      ),
    );

    if (widget.tooltip != null && widget.tooltip!.isNotEmpty) {
      content = Tooltip(message: widget.tooltip!, child: content);
    }
    return content;
  }
}

/// Subtle fade + slight vertical slide transition for page/tab switches.
class CelestialPageTransition extends StatelessWidget {
  final Object transitionKey;
  final Widget child;
  final Duration duration;

  const CelestialPageTransition({
    super.key,
    required this.transitionKey,
    required this.child,
    this.duration = CelestialMotion.normal,
  });

  @override
  Widget build(BuildContext context) {
    final resolved = CelestialMotion.resolve(context, duration);
    if (resolved == Duration.zero) {
      return KeyedSubtree(key: ValueKey(transitionKey), child: child);
    }
    return AnimatedSwitcher(
      duration: resolved,
      switchInCurve: CelestialMotion.enter,
      switchOutCurve: CelestialMotion.exit,
      transitionBuilder: (child, animation) {
        final slide = Tween<Offset>(
          begin: const Offset(0, 0.015),
          end: Offset.zero,
        ).animate(animation);
        return FadeTransition(
          opacity: animation,
          child: SlideTransition(position: slide, child: child),
        );
      },
      child: KeyedSubtree(key: ValueKey(transitionKey), child: child),
    );
  }
}
