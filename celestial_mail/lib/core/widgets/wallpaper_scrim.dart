import 'dart:io';
import 'dart:ui';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../theme/celestial_colors.dart';
import '../theme/theme_provider.dart';

/// Full background wallpaper with preset gradients, custom image support,
/// blur, opacity, overlay dimming, and radial vignette.
class WallpaperScrim extends ConsumerWidget {
  final Widget child;

  const WallpaperScrim({super.key, required this.child});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final settings = ref.watch(themeSettingsProvider);
    final palette = CelestialThemePalette.of(context);

    return Stack(
      children: [
        Positioned.fill(
          child: RepaintBoundary(
            child: WallpaperCanvas(
              settings: settings,
              isDark: palette.isDark,
              basePageColor: palette.page,
            ),
          ),
        ),
        Positioned.fill(child: child),
      ],
    );
  }
}

/// Reusable wallpaper renderer used by both [WallpaperScrim] and the live
/// preview in Appearance Settings.
class WallpaperCanvas extends StatelessWidget {
  final ThemeSettings settings;
  final bool isDark;
  final Color basePageColor;
  final int decodeCacheWidth;

  const WallpaperCanvas({
    super.key,
    required this.settings,
    required this.isDark,
    required this.basePageColor,
    this.decodeCacheWidth = 1920,
  });

  List<Color> _presetGradient(CelestialWallpaper preset) {
    switch (preset) {
      case CelestialWallpaper.none:
        return [basePageColor, basePageColor];
      case CelestialWallpaper.aurora:
        return isDark
            ? const [Color(0xFF071B2E), Color(0xFF0F1B3D), Color(0xFF1A1138)]
            : const [Color(0xFFE7F0FF), Color(0xFFF3F6FC), Color(0xFFE9E6FF)];
      case CelestialWallpaper.ocean:
        return isDark
            ? const [Color(0xFF041C32), Color(0xFF062C47), Color(0xFF0A192F)]
            : const [Color(0xFFE2F1FF), Color(0xFFF0F6FF), Color(0xFFDCECFB)];
      case CelestialWallpaper.forest:
        return isDark
            ? const [Color(0xFF051D1A), Color(0xFF0A2E25), Color(0xFF081C20)]
            : const [Color(0xFFE3F5EE), Color(0xFFF2F9F5), Color(0xFFDDF0E5)];
      case CelestialWallpaper.nebula:
        return isDark
            ? const [Color(0xFF1F0D2E), Color(0xFF14183A), Color(0xFF2B102E)]
            : const [Color(0xFFF4E8FF), Color(0xFFF6F2FC), Color(0xFFFFE9F3)];
      case CelestialWallpaper.midnight:
        return isDark
            ? const [Color(0xFF090D16), Color(0xFF111827), Color(0xFF060911)]
            : const [Color(0xFFEAEEF6), Color(0xFFF4F6FB), Color(0xFFE2E8F4)];
      case CelestialWallpaper.custom:
        return [basePageColor, basePageColor];
    }
  }

  Color _presetGlowColor(CelestialWallpaper preset) {
    switch (preset) {
      case CelestialWallpaper.aurora:
        return isDark ? const Color(0xFF38BDF8) : const Color(0xFF60A5FA);
      case CelestialWallpaper.ocean:
        return isDark ? const Color(0xFF0EA5E9) : const Color(0xFF38BDF8);
      case CelestialWallpaper.forest:
        return isDark ? const Color(0xFF10B981) : const Color(0xFF34D399);
      case CelestialWallpaper.nebula:
        return isDark ? const Color(0xFFC084FC) : const Color(0xFFA855F7);
      case CelestialWallpaper.midnight:
        return isDark ? const Color(0xFF6366F1) : const Color(0xFF818CF8);
      case CelestialWallpaper.none:
      case CelestialWallpaper.custom:
        return Colors.transparent;
    }
  }

  BoxFit _boxFitFor(WallpaperPosition pos) {
    switch (pos) {
      case WallpaperPosition.fill:
        return BoxFit.cover;
      case WallpaperPosition.fit:
        return BoxFit.contain;
      case WallpaperPosition.stretch:
        return BoxFit.fill;
      case WallpaperPosition.center:
      case WallpaperPosition.tile:
        return BoxFit.none;
    }
  }

  Widget _buildWallpaperLayer() {
    if (settings.wallpaper == CelestialWallpaper.custom &&
        settings.customWallpaperPath != null &&
        settings.customWallpaperPath!.isNotEmpty) {
      final file = File(settings.customWallpaperPath!);
      if (file.existsSync()) {
        final provider = ResizeImage.resizeIfNeeded(
          decodeCacheWidth,
          null,
          FileImage(file),
        );
        return ClipRect(
          child: Transform.scale(
            scale: settings.wallpaperZoom.clamp(1.0, 2.2),
            alignment: Alignment(
              settings.wallpaperFocusX.clamp(-1.0, 1.0),
              settings.wallpaperFocusY.clamp(-1.0, 1.0),
            ),
            child: Image(
              image: provider,
              fit: _boxFitFor(settings.wallpaperPosition),
              repeat: settings.wallpaperPosition == WallpaperPosition.tile
                  ? ImageRepeat.repeat
                  : ImageRepeat.noRepeat,
              alignment: Alignment(
                settings.wallpaperFocusX.clamp(-1.0, 1.0),
                settings.wallpaperFocusY.clamp(-1.0, 1.0),
              ),
              width: double.infinity,
              height: double.infinity,
              filterQuality: FilterQuality.medium,
              gaplessPlayback: true,
              errorBuilder: (_, _, _) =>
                  _buildPresetLayer(CelestialWallpaper.aurora),
            ),
          ),
        );
      }
    }
    return _buildPresetLayer(settings.wallpaper);
  }

  Widget _buildPresetLayer(CelestialWallpaper preset) {
    final colors = _presetGradient(preset);
    final glow = _presetGlowColor(preset);
    return Stack(
      fit: StackFit.expand,
      children: [
        DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
              colors: colors,
            ),
          ),
        ),
        if (glow != Colors.transparent)
          DecoratedBox(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: const Alignment(-0.45, -0.5),
                radius: 0.95,
                colors: [
                  glow.withValues(alpha: isDark ? 0.28 : 0.22),
                  Colors.transparent,
                ],
              ),
            ),
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    if (!settings.hasActiveWallpaper) {
      return ColoredBox(color: basePageColor);
    }

    Widget wallpaperWidget = _buildWallpaperLayer();
    if (settings.blurIntensity > 0.1) {
      wallpaperWidget = ImageFiltered(
        imageFilter: ImageFilter.blur(
          sigmaX: settings.blurIntensity,
          sigmaY: settings.blurIntensity,
          tileMode: TileMode.clamp,
        ),
        child: wallpaperWidget,
      );
    }

    return ClipRect(
      child: Stack(
        fit: StackFit.expand,
        children: [
          ColoredBox(color: basePageColor),
          Opacity(
            opacity: settings.wallpaperOpacity.clamp(0.0, 1.0),
            child: wallpaperWidget,
          ),
          if (settings.overlayDarkness > 0.005)
            ColoredBox(
              color: (isDark ? Colors.black : Colors.white).withValues(
                alpha: settings.overlayDarkness.clamp(0.0, 0.95),
              ),
            ),
          if (settings.vignetteIntensity > 0.005)
            DecoratedBox(
              decoration: BoxDecoration(
                gradient: RadialGradient(
                  center: Alignment.center,
                  radius: 1.05,
                  stops: const [0.35, 1.0],
                  colors: [
                    Colors.transparent,
                    Colors.black.withValues(
                      alpha:
                          (settings.vignetteIntensity * (isDark ? 0.85 : 0.45))
                              .clamp(0.0, 0.9),
                    ),
                  ],
                ),
              ),
            ),
        ],
      ),
    );
  }
}
