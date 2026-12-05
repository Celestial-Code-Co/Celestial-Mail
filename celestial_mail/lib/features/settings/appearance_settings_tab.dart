import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/widgets/wallpaper_scrim.dart';

class AppearanceSettingsTab extends ConsumerStatefulWidget {
  final CelestialThemePalette palette;

  const AppearanceSettingsTab({super.key, required this.palette});

  @override
  ConsumerState<AppearanceSettingsTab> createState() =>
      _AppearanceSettingsTabState();
}

class _AppearanceSettingsTabState extends ConsumerState<AppearanceSettingsTab> {
  late ThemeSettings _draft;
  bool _hasPendingChanges = false;
  bool _isSaving = false;
  String? _statusMessage;
  bool _isError = false;

  @override
  void initState() {
    super.initState();
    _draft = ref.read(themeSettingsProvider);
  }

  void _updateDraft(ThemeSettings next) {
    setState(() {
      _draft = next;
      _hasPendingChanges = true;
      _statusMessage = null;
      _isError = false;
    });
  }

  Future<void> _pickCustomWallpaper() async {
    try {
      final path = await NativeMailService.instance.pickImageFile(
        title: 'Choose Wallpaper Image (PNG, JPG, JPEG, WebP)',
      );
      if (path == null || path.trim().isEmpty) return;
      final lower = path.toLowerCase();
      if (!lower.endsWith('.png') &&
          !lower.endsWith('.jpg') &&
          !lower.endsWith('.jpeg') &&
          !lower.endsWith('.webp')) {
        setState(() {
          _statusMessage = 'Unsupported image format. Please choose PNG, JPG, JPEG, or WebP.';
          _isError = true;
        });
        return;
      }
      if (!File(path).existsSync()) {
        setState(() {
          _statusMessage = 'Selected image file could not be found.';
          _isError = true;
        });
        return;
      }
      _updateDraft(
        _draft.copyWith(
          wallpaper: CelestialWallpaper.custom,
          customWallpaperPath: () => path,
        ),
      );
    } catch (e) {
      if (mounted) {
        setState(() {
          _statusMessage = 'Failed to open file picker: $e';
          _isError = true;
        });
      }
    }
  }

  Future<void> _applyWallpaper() async {
    setState(() {
      _isSaving = true;
      _statusMessage = null;
      _isError = false;
    });
    try {
      await ref
          .read(themeSettingsProvider.notifier)
          .applyWallpaperSettings(_draft);
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _hasPendingChanges = false;
        _statusMessage = 'Wallpaper settings applied and saved.';
        _isError = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _statusMessage = 'Failed to save wallpaper settings: $e';
        _isError = true;
      });
    }
  }

  Future<void> _removeCustomWallpaper() async {
    setState(() {
      _isSaving = true;
      _statusMessage = null;
    });
    try {
      await ref.read(themeSettingsProvider.notifier).removeCustomWallpaper();
      if (!mounted) return;
      setState(() {
        _draft = ref.read(themeSettingsProvider);
        _hasPendingChanges = false;
        _isSaving = false;
        _statusMessage = 'Custom wallpaper removed.';
        _isError = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _statusMessage = 'Failed to remove custom wallpaper: $e';
        _isError = true;
      });
    }
  }

  Future<void> _restoreDefaults() async {
    setState(() {
      _isSaving = true;
      _statusMessage = null;
    });
    try {
      await ref.read(themeSettingsProvider.notifier).restoreDefaultAppearance();
      if (!mounted) return;
      setState(() {
        _draft = ref.read(themeSettingsProvider);
        _hasPendingChanges = false;
        _isSaving = false;
        _statusMessage =
            'Restored default appearance for ${_draft.themeMode == ThemeMode.light
                ? 'Light'
                : _draft.themeMode == ThemeMode.dark
                ? 'Dark'
                : 'System'} theme.';
        _isError = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _isSaving = false;
        _statusMessage = 'Failed to restore defaults: $e';
        _isError = true;
      });
    }
  }

  String _presetLabel(CelestialWallpaper preset) {
    switch (preset) {
      case CelestialWallpaper.none:
        return 'None (Solid)';
      case CelestialWallpaper.aurora:
        return 'Aurora';
      case CelestialWallpaper.ocean:
        return 'Ocean';
      case CelestialWallpaper.forest:
        return 'Forest';
      case CelestialWallpaper.nebula:
        return 'Nebula';
      case CelestialWallpaper.midnight:
        return 'Midnight';
      case CelestialWallpaper.custom:
        return 'Custom Image';
    }
  }

  String _positionLabel(WallpaperPosition pos) {
    switch (pos) {
      case WallpaperPosition.fill:
        return 'Fill';
      case WallpaperPosition.fit:
        return 'Fit';
      case WallpaperPosition.stretch:
        return 'Stretch';
      case WallpaperPosition.center:
        return 'Center';
      case WallpaperPosition.tile:
        return 'Tile';
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = widget.palette;
    final liveSettings = ref.watch(themeSettingsProvider);

    if (!_hasPendingChanges) _draft = liveSettings;

    final customFileName =
        _draft.customWallpaperPath != null &&
            _draft.customWallpaperPath!.isNotEmpty
        ? File(_draft.customWallpaperPath!).uri.pathSegments.last
        : null;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        // 1. Theme mode follows the device by default, with explicit overrides.
        _AppearanceCard(
          title: 'THEME MODE',
          palette: palette,
          children: [
            Wrap(
              spacing: 12,
              runSpacing: 10,
              children: [
                _ChoicePill(
                  label: 'Light',
                  icon: Icons.light_mode_rounded,
                  isSelected: liveSettings.themeMode == ThemeMode.light,
                  onTap: () async {
                    await ref
                        .read(themeSettingsProvider.notifier)
                        .setThemeMode(ThemeMode.light);
                    if (mounted) {
                      setState(() {
                        _draft = _draft.copyWith(themeMode: ThemeMode.light);
                      });
                    }
                  },
                  palette: palette,
                ),
                _ChoicePill(
                  label: 'System',
                  icon: Icons.settings_suggest_rounded,
                  isSelected: liveSettings.themeMode == ThemeMode.system,
                  onTap: () async {
                    await ref
                        .read(themeSettingsProvider.notifier)
                        .setThemeMode(ThemeMode.system);
                    if (mounted)
                      setState(() {
                        _draft = _draft.copyWith(themeMode: ThemeMode.system);
                      });
                  },
                  palette: palette,
                ),
                _ChoicePill(
                  label: 'Dark',
                  icon: Icons.dark_mode_rounded,
                  isSelected: liveSettings.themeMode == ThemeMode.dark,
                  onTap: () async {
                    await ref
                        .read(themeSettingsProvider.notifier)
                        .setThemeMode(ThemeMode.dark);
                    if (mounted) {
                      setState(() {
                        _draft = _draft.copyWith(themeMode: ThemeMode.dark);
                      });
                    }
                  },
                  palette: palette,
                ),
              ],
            ),
          ],
        ),
        const SizedBox(height: 18),

        // 2. Live Preview + Preset & Custom Wallpaper Picker
        _AppearanceCard(
          title: 'WALLPAPER & LIVE PREVIEW',
          palette: palette,
          children: [
            Container(
              height: 170,
              width: double.infinity,
              clipBehavior: Clip.antiAlias,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(10),
                border: Border.all(color: palette.border),
              ),
              child: Stack(
                fit: StackFit.expand,
                children: [
                  WallpaperCanvas(
                    settings: _draft,
                    isDark:
                        (_draft.themeMode == ThemeMode.dark ||
                        (_draft.themeMode == ThemeMode.system &&
                            palette.isDark)),
                    basePageColor:
                        (_draft.themeMode == ThemeMode.dark ||
                            (_draft.themeMode == ThemeMode.system &&
                                palette.isDark))
                        ? CelestialColors.darkPage
                        : CelestialColors.lightPage,
                    decodeCacheWidth: 720,
                  ),
                  // Sample UI overlay so user can verify text readability
                  Row(
                    children: [
                      Container(
                        width: 110,
                        padding: const EdgeInsets.all(10),
                        decoration: BoxDecoration(
                          color: _draft.panelColor(
                            palette,
                            palette.surface,
                            showWallpaperInArea: _draft.showInSidebar,
                          ),
                          border: Border(
                            right: BorderSide(color: palette.border),
                          ),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              'Inbox',
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 11.5,
                                fontWeight: FontWeight.w700,
                              ),
                            ),
                            const SizedBox(height: 6),
                            Text(
                              'Sent',
                              style: TextStyle(
                                color: palette.textSecondary,
                                fontSize: 11,
                              ),
                            ),
                            const SizedBox(height: 4),
                            Text(
                              'Archive',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 11,
                              ),
                            ),
                          ],
                        ),
                      ),
                      Expanded(
                        child: Container(
                          padding: const EdgeInsets.all(12),
                          color: _draft.panelColor(
                            palette,
                            palette.content,
                            showWallpaperInArea: _draft.showInReadingPane,
                          ),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            mainAxisAlignment: MainAxisAlignment.center,
                            children: [
                              Text(
                                'Preview: Readability & Contrast',
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13,
                                  fontWeight: FontWeight.w700,
                                ),
                              ),
                              const SizedBox(height: 4),
                              Text(
                                'Messages, folders, and settings remain sharp over your wallpaper.',
                                style: TextStyle(
                                  color: palette.textSecondary,
                                  fontSize: 11.5,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            const SizedBox(height: 14),
            Text(
              'BUILT-IN PRESETS',
              style: TextStyle(
                color: palette.muted,
                fontSize: 10.5,
                fontWeight: FontWeight.w700,
                letterSpacing: 0.7,
              ),
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 10,
              runSpacing: 8,
              children: CelestialWallpaper.values
                  .where((w) => w != CelestialWallpaper.custom)
                  .map(
                    (preset) => _ChoicePill(
                      label: _presetLabel(preset),
                      isSelected: _draft.wallpaper == preset,
                      onTap: () =>
                          _updateDraft(_draft.copyWith(wallpaper: preset)),
                      palette: palette,
                    ),
                  )
                  .toList(),
            ),
            const SizedBox(height: 16),
            Text(
              'CUSTOM IMAGE (PNG, JPG, JPEG, WEBP)',
              style: TextStyle(
                color: palette.muted,
                fontSize: 10.5,
                fontWeight: FontWeight.w700,
                letterSpacing: 0.7,
              ),
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 10,
              runSpacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                ElevatedButton.icon(
                  onPressed: _isSaving ? null : _pickCustomWallpaper,
                  icon: const Icon(Icons.image_outlined, size: 16),
                  label: const Text('Choose Custom Wallpaper'),
                  style: ElevatedButton.styleFrom(
                    backgroundColor: palette.accent,
                    foregroundColor: palette.actionText,
                    elevation: 0,
                  ),
                ),
                if (customFileName != null)
                  OutlinedButton.icon(
                    onPressed: _isSaving ? null : _removeCustomWallpaper,
                    icon: const Icon(Icons.delete_outline_rounded, size: 16),
                    label: Text('Remove ($customFileName)'),
                  ),
              ],
            ),
          ],
        ),
        const SizedBox(height: 18),

        // 3. Customization Sliders & Position
        _AppearanceCard(
          title: 'WALLPAPER CUSTOMIZATION',
          palette: palette,
          children: [
            Text(
              'POSITION',
              style: TextStyle(
                color: palette.muted,
                fontSize: 10.5,
                fontWeight: FontWeight.w700,
                letterSpacing: 0.7,
              ),
            ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: WallpaperPosition.values
                  .map(
                    (pos) => _ChoicePill(
                      label: _positionLabel(pos),
                      isSelected: _draft.wallpaperPosition == pos,
                      onTap: () =>
                          _updateDraft(_draft.copyWith(wallpaperPosition: pos)),
                      palette: palette,
                    ),
                  )
                  .toList(),
            ),
            const SizedBox(height: 14),
            _SliderRow(
              label: 'Zoom & crop',
              valueLabel: '${(_draft.wallpaperZoom * 100).round()}%',
              value: _draft.wallpaperZoom,
              min: 1.0,
              max: 2.2,
              onChanged: (v) => _updateDraft(_draft.copyWith(wallpaperZoom: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Horizontal focus',
              valueLabel: _draft.wallpaperFocusX.toStringAsFixed(1),
              value: _draft.wallpaperFocusX,
              min: -1.0,
              max: 1.0,
              onChanged: (v) =>
                  _updateDraft(_draft.copyWith(wallpaperFocusX: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Vertical focus',
              valueLabel: _draft.wallpaperFocusY.toStringAsFixed(1),
              value: _draft.wallpaperFocusY,
              min: -1.0,
              max: 1.0,
              onChanged: (v) =>
                  _updateDraft(_draft.copyWith(wallpaperFocusY: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Blur Intensity',
              valueLabel: '${_draft.blurIntensity.toStringAsFixed(0)} px',
              value: _draft.blurIntensity,
              min: 0.0,
              max: 30.0,
              onChanged: (v) => _updateDraft(_draft.copyWith(blurIntensity: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Wallpaper Opacity',
              valueLabel: '${(_draft.wallpaperOpacity * 100).round()}%',
              value: _draft.wallpaperOpacity,
              min: 0.0,
              max: 1.0,
              onChanged: (v) =>
                  _updateDraft(_draft.copyWith(wallpaperOpacity: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Vignette Intensity',
              valueLabel: '${(_draft.vignetteIntensity * 100).round()}%',
              value: _draft.vignetteIntensity,
              min: 0.0,
              max: 1.0,
              onChanged: (v) =>
                  _updateDraft(_draft.copyWith(vignetteIntensity: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Overlay Darkness / Background Dimming',
              valueLabel: '${(_draft.overlayDarkness * 100).round()}%',
              value: _draft.overlayDarkness,
              min: 0.0,
              max: 0.95,
              onChanged: (v) =>
                  _updateDraft(_draft.copyWith(overlayDarkness: v)),
              palette: palette,
            ),
            _SliderRow(
              label: 'Panel Readability Opacity',
              valueLabel: '${(_draft.glassOpacity * 100).round()}%',
              value: _draft.glassOpacity,
              min: 0.55,
              max: 1.0,
              onChanged: (v) => _updateDraft(_draft.copyWith(glassOpacity: v)),
              palette: palette,
            ),
          ],
        ),
        const SizedBox(height: 18),

        // 4. Area Visibility & Actions
        _AppearanceCard(
          title: 'WALLPAPER VISIBILITY BY AREA',
          palette: palette,
          children: [
            Wrap(
              spacing: 12,
              runSpacing: 8,
              children: [
                FilterChip(
                  label: const Text('Sidebar'),
                  selected: _draft.showInSidebar,
                  onSelected: (v) =>
                      _updateDraft(_draft.copyWith(showInSidebar: v)),
                ),
                FilterChip(
                  label: const Text('Message List'),
                  selected: _draft.showInMessageList,
                  onSelected: (v) =>
                      _updateDraft(_draft.copyWith(showInMessageList: v)),
                ),
                FilterChip(
                  label: const Text('Reading Pane'),
                  selected: _draft.showInReadingPane,
                  onSelected: (v) =>
                      _updateDraft(_draft.copyWith(showInReadingPane: v)),
                ),
                FilterChip(
                  label: const Text('Settings'),
                  selected: _draft.showInSettings,
                  onSelected: (v) =>
                      _updateDraft(_draft.copyWith(showInSettings: v)),
                ),
              ],
            ),
            const SizedBox(height: 16),
            if (_statusMessage != null) ...[
              Text(
                _statusMessage!,
                style: TextStyle(
                  color: _isError ? palette.danger : palette.statusOnline,
                  fontSize: 12,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 10),
            ],
            Wrap(
              spacing: 10,
              runSpacing: 8,
              children: [
                ElevatedButton.icon(
                  onPressed: _isSaving ? null : _applyWallpaper,
                  icon: const Icon(Icons.check_rounded, size: 16),
                  label: Text(_isSaving ? 'Applying…' : 'Apply Wallpaper'),
                  style: ElevatedButton.styleFrom(
                    backgroundColor: palette.accent,
                    foregroundColor: palette.actionText,
                    elevation: 0,
                  ),
                ),
                OutlinedButton.icon(
                  onPressed: _isSaving ? null : _restoreDefaults,
                  icon: const Icon(Icons.restore_rounded, size: 16),
                  label: const Text('Restore Default Appearance'),
                ),
              ],
            ),
          ],
        ),
      ],
    );
  }
}

class _AppearanceCard extends StatelessWidget {
  final String title;
  final CelestialThemePalette palette;
  final List<Widget> children;

  const _AppearanceCard({
    required this.title,
    required this.palette,
    required this.children,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(18),
      decoration: BoxDecoration(
        color: palette.soft,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title,
            style: TextStyle(
              color: palette.muted,
              fontSize: 11,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.8,
            ),
          ),
          const SizedBox(height: 12),
          ...children,
        ],
      ),
    );
  }
}

class _ChoicePill extends StatelessWidget {
  final String label;
  final IconData? icon;
  final bool isSelected;
  final VoidCallback onTap;
  final CelestialThemePalette palette;

  const _ChoicePill({
    required this.label,
    this.icon,
    required this.isSelected,
    required this.onTap,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration: BoxDecoration(
          color: isSelected
              ? palette.accent.withValues(alpha: 0.16)
              : palette.content,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: isSelected ? palette.accent : palette.border,
            width: isSelected ? 1.5 : 1.0,
          ),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (icon != null) ...[
              Icon(
                icon,
                size: 15,
                color: isSelected ? palette.accent : palette.textSecondary,
              ),
              const SizedBox(width: 6),
            ],
            Text(
              label,
              style: TextStyle(
                color: isSelected ? palette.text : palette.textSecondary,
                fontSize: 12.5,
                fontWeight: isSelected ? FontWeight.w600 : FontWeight.w500,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _SliderRow extends StatelessWidget {
  final String label;
  final String valueLabel;
  final double value;
  final double min;
  final double max;
  final ValueChanged<double> onChanged;
  final CelestialThemePalette palette;

  const _SliderRow({
    required this.label,
    required this.valueLabel,
    required this.value,
    required this.min,
    required this.max,
    required this.onChanged,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Row(
        children: [
          SizedBox(
            width: 240,
            child: Text(
              label,
              style: TextStyle(
                color: palette.text,
                fontSize: 12.5,
                fontWeight: FontWeight.w500,
              ),
            ),
          ),
          Expanded(
            child: Slider(
              value: value.clamp(min, max),
              min: min,
              max: max,
              onChanged: onChanged,
            ),
          ),
          SizedBox(
            width: 56,
            child: Text(
              valueLabel,
              textAlign: TextAlign.right,
              style: TextStyle(
                color: palette.muted,
                fontSize: 12,
                fontFeatures: const [FontFeature.tabularFigures()],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
