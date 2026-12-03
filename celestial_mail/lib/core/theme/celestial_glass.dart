import 'dart:ui';
import 'package:flutter/material.dart';
import 'celestial_colors.dart';

/// Reusable glassmorphic panel matching the CELESTIAL Mail XAML styling:
/// - Corner radius (14px - 24px)
/// - 1px subtle border
/// - Specular sheen top edge
/// - Soft shadow
/// - High-opacity glass tint with BackdropFilter
class CelestialGlassPanel extends StatelessWidget {
  final Widget child;
  final double borderRadius;
  final EdgeInsetsGeometry? padding;
  final EdgeInsetsGeometry? margin;
  final double blurRadius;
  final double opacity;
  final BoxBorder? customBorder;
  final bool enableSheen;
  final VoidCallback? onTap;

  const CelestialGlassPanel({
    super.key,
    required this.child,
    this.borderRadius = 20.0,
    this.padding,
    this.margin,
    this.blurRadius = 24.0,
    this.opacity = 1.0,
    this.customBorder,
    this.enableSheen = true,
    this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    Widget content = ClipRRect(
      borderRadius: BorderRadius.circular(borderRadius),
      child: BackdropFilter(
        filter: ImageFilter.blur(sigmaX: blurRadius, sigmaY: blurRadius),
        child: Container(
          padding: padding,
          decoration: BoxDecoration(
            color: palette.glassTint.withOpacity(palette.glassTint.opacity * opacity),
            borderRadius: BorderRadius.circular(borderRadius),
            border: customBorder ??
                Border.all(
                  color: palette.border,
                  width: 1.0,
                ),
            boxShadow: [
              BoxShadow(
                color: Colors.black.withOpacity(palette.isDark ? 0.35 : 0.12),
                blurRadius: 24,
                offset: const Offset(0, 8),
              ),
            ],
          ),
          child: Stack(
            children: [
              if (enableSheen)
                Positioned(
                  top: 0,
                  left: 0,
                  right: 0,
                  height: 1,
                  child: Container(
                    decoration: BoxDecoration(
                      gradient: LinearGradient(
                        colors: [
                          palette.topEdge.withOpacity(palette.isDark ? 0.2 : 0.6),
                          palette.topEdge.withOpacity(palette.isDark ? 0.05 : 0.1),
                        ],
                      ),
                    ),
                  ),
                ),
              child,
            ],
          ),
        ),
      ),
    );

    if (onTap != null) {
      content = MouseRegion(
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          onTap: onTap,
          child: content,
        ),
      );
    }

    if (margin != null) {
      return Padding(
        padding: margin!,
        child: content,
      );
    }

    return content;
  }
}

