import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'celestial_colors.dart';
import '../repositories/mail_repository.dart';
import '../../features/mail/mail_provider.dart';

class ThemeSettings {
  final CelestialThemeMode celestialThemeMode;
  final ThemeMode themeMode;
  final bool isAmoledBlack;
  final CelestialWallpaper wallpaper;
  final String? customWallpaperPath;
  final WallpaperPosition wallpaperPosition;
  final double glassOpacity;
  final double blurIntensity;
  final double wallpaperOpacity;
  final double vignetteIntensity;
  final double overlayDarkness;
  final double wallpaperZoom;
  final double wallpaperFocusX;
  final double wallpaperFocusY;
  final bool showInSidebar;
  final bool showInMessageList;
  final bool showInReadingPane;
  final bool showInSettings;
  final String? persistenceError;

  const ThemeSettings({
    this.celestialThemeMode = CelestialThemeMode.system,
    this.themeMode = ThemeMode.system,
    this.isAmoledBlack = false,
    this.wallpaper = CelestialWallpaper.aurora,
    this.customWallpaperPath,
    this.wallpaperPosition = WallpaperPosition.fill,
    this.glassOpacity = 0.84,
    this.blurIntensity = 14.0,
    this.wallpaperOpacity = 0.78,
    this.vignetteIntensity = 0.55,
    this.overlayDarkness = 0.42,
    this.wallpaperZoom = 1.0,
    this.wallpaperFocusX = 0.0,
    this.wallpaperFocusY = 0.0,
    this.showInSidebar = true,
    this.showInMessageList = true,
    this.showInReadingPane = false,
    this.showInSettings = true,
    this.persistenceError,
  });

  factory ThemeSettings.defaultsFor(
    ThemeMode mode, {
    CelestialThemeMode? celestialMode,
  }) {
    final effectiveMode = celestialMode ??
        switch (mode) {
          ThemeMode.light => CelestialThemeMode.light,
          ThemeMode.dark => CelestialThemeMode.dark,
          ThemeMode.system => CelestialThemeMode.system,
        };
    if (effectiveMode == CelestialThemeMode.amoled) {
      return const ThemeSettings(
        celestialThemeMode: CelestialThemeMode.amoled,
        themeMode: ThemeMode.dark,
        isAmoledBlack: true,
        wallpaper: CelestialWallpaper.none,
        customWallpaperPath: null,
        wallpaperPosition: WallpaperPosition.fill,
        glassOpacity: 0.90,
        blurIntensity: 10.0,
        wallpaperOpacity: 0.50,
        vignetteIntensity: 0.45,
        overlayDarkness: 0.65,
        showInSidebar: true,
        showInMessageList: true,
        showInReadingPane: false,
        showInSettings: true,
      );
    }
    final isLight = mode != ThemeMode.dark;
    if (isLight) {
      return ThemeSettings(
        celestialThemeMode: effectiveMode,
        themeMode: mode,
        isAmoledBlack: false,
        wallpaper: CelestialWallpaper.aurora,
        customWallpaperPath: null,
        wallpaperPosition: WallpaperPosition.fill,
        glassOpacity: 0.88,
        blurIntensity: 10.0,
        wallpaperOpacity: 0.60,
        vignetteIntensity: 0.20,
        overlayDarkness: 0.25,
        showInSidebar: true,
        showInMessageList: true,
        showInReadingPane: false,
        showInSettings: true,
      );
    }
    return ThemeSettings(
      celestialThemeMode: effectiveMode,
      themeMode: ThemeMode.dark,
      isAmoledBlack: false,
      wallpaper: CelestialWallpaper.aurora,
      customWallpaperPath: null,
      wallpaperPosition: WallpaperPosition.fill,
      glassOpacity: 0.84,
      blurIntensity: 14.0,
      wallpaperOpacity: 0.78,
      vignetteIntensity: 0.55,
      overlayDarkness: 0.42,
      showInSidebar: true,
      showInMessageList: true,
      showInReadingPane: false,
      showInSettings: true,
    );
  }

  bool get hasActiveWallpaper =>
      wallpaper != CelestialWallpaper.none &&
      (wallpaper != CelestialWallpaper.custom ||
          (customWallpaperPath != null && customWallpaperPath!.isNotEmpty));

  /// Returns an appropriately opaque or translucent panel color that preserves
  /// text readability over the active wallpaper.
  Color panelColor(
    CelestialThemePalette palette,
    Color baseColor, {
    required bool showWallpaperInArea,
  }) {
    if (!hasActiveWallpaper || !showWallpaperInArea) {
      return baseColor;
    }
    return baseColor.withValues(alpha: glassOpacity.clamp(0.55, 0.98));
  }

  ThemeSettings copyWith({
    CelestialThemeMode? celestialThemeMode,
    ThemeMode? themeMode,
    bool? isAmoledBlack,
    CelestialWallpaper? wallpaper,
    String? Function()? customWallpaperPath,
    WallpaperPosition? wallpaperPosition,
    double? glassOpacity,
    double? blurIntensity,
    double? wallpaperOpacity,
    double? vignetteIntensity,
    double? overlayDarkness,
    double? wallpaperZoom,
    double? wallpaperFocusX,
    double? wallpaperFocusY,
    bool? showInSidebar,
    bool? showInMessageList,
    bool? showInReadingPane,
    bool? showInSettings,
    String? Function()? persistenceError,
  }) {
    return ThemeSettings(
      celestialThemeMode: celestialThemeMode ?? this.celestialThemeMode,
      themeMode: themeMode ?? this.themeMode,
      isAmoledBlack: isAmoledBlack ?? this.isAmoledBlack,
      wallpaper: wallpaper ?? this.wallpaper,
      customWallpaperPath: customWallpaperPath != null
          ? customWallpaperPath()
          : this.customWallpaperPath,
      wallpaperPosition: wallpaperPosition ?? this.wallpaperPosition,
      glassOpacity: glassOpacity ?? this.glassOpacity,
      blurIntensity: blurIntensity ?? this.blurIntensity,
      wallpaperOpacity: wallpaperOpacity ?? this.wallpaperOpacity,
      vignetteIntensity: vignetteIntensity ?? this.vignetteIntensity,
      overlayDarkness: overlayDarkness ?? this.overlayDarkness,
      wallpaperZoom: wallpaperZoom ?? this.wallpaperZoom,
      wallpaperFocusX: wallpaperFocusX ?? this.wallpaperFocusX,
      wallpaperFocusY: wallpaperFocusY ?? this.wallpaperFocusY,
      showInSidebar: showInSidebar ?? this.showInSidebar,
      showInMessageList: showInMessageList ?? this.showInMessageList,
      showInReadingPane: showInReadingPane ?? this.showInReadingPane,
      showInSettings: showInSettings ?? this.showInSettings,
      persistenceError: persistenceError != null
          ? persistenceError()
          : this.persistenceError,
    );
  }
}

class ThemeSettingsNotifier extends Notifier<ThemeSettings> {
  MailRepository get _repo => ref.read(mailRepositoryProvider);
  bool _hasLoadedPersistedSettings = false;
  bool _isLoadingPersistedSettings = false;

  @override
  ThemeSettings build() {
    ref.listen<MailState>(mailProvider, (previous, next) {
      if (next.isInitialLoadDone &&
          !next.isStartupInitializing &&
          next.startupError == null) {
        Future.microtask(loadPersistedSettings);
      }
    });
    final mailState = ref.read(mailProvider);
    if (mailState.isInitialLoadDone &&
        !mailState.isStartupInitializing &&
        mailState.startupError == null) {
      Future.microtask(loadPersistedSettings);
    }
    return const ThemeSettings();
  }

  Future<void> reloadPersistedSettings() async {
    _hasLoadedPersistedSettings = false;
    await loadPersistedSettings();
  }

  Future<void> loadPersistedSettings() async {
    if (_hasLoadedPersistedSettings || _isLoadingPersistedSettings) return;
    _isLoadingPersistedSettings = true;
    try {
      final settings = await _repo.getSettings();
      ThemeMode mode = state.themeMode;
      CelestialThemeMode cMode = state.celestialThemeMode;

      if (settings.containsKey('theme_mode')) {
        switch (settings['theme_mode']) {
          case 'dark':
            mode = ThemeMode.dark;
            cMode = CelestialThemeMode.dark;
            break;
          case 'system':
            mode = ThemeMode.system;
            cMode = CelestialThemeMode.system;
            break;
          case 'amoled':
            mode = ThemeMode.dark;
            cMode = CelestialThemeMode.amoled;
            break;
          case 'light':
            mode = ThemeMode.light;
            cMode = CelestialThemeMode.light;
            break;
        }
      }

      final defaults = ThemeSettings.defaultsFor(mode, celestialMode: cMode);

      CelestialWallpaper wall = defaults.wallpaper;
      if (settings.containsKey('wallpaper')) {
        wall = CelestialWallpaper.values.firstWhere(
          (w) => w.name == settings['wallpaper'],
          orElse: () => defaults.wallpaper,
        );
      }

      final customPath = settings['custom_wallpaper_path'];
      final effectivePath = (customPath != null && customPath.trim().isNotEmpty)
          ? customPath.trim()
          : null;
      if (wall == CelestialWallpaper.custom && effectivePath == null) {
        wall = defaults.wallpaper;
      }

      WallpaperPosition position = defaults.wallpaperPosition;
      if (settings.containsKey('wallpaper_position')) {
        position = WallpaperPosition.values.firstWhere(
          (p) => p.name == settings['wallpaper_position'],
          orElse: () => defaults.wallpaperPosition,
        );
      }

      double parseDouble(String key, double fallback, double min, double max) {
        final raw = settings[key];
        if (raw == null) return fallback;
        final parsed = double.tryParse(raw);
        if (parsed == null) return fallback;
        return parsed.clamp(min, max);
      }

      bool parseBool(String key, bool fallback) {
        final raw = settings[key];
        if (raw == null) return fallback;
        return raw.toLowerCase() == 'true';
      }

      final isAmoled = cMode == CelestialThemeMode.amoled;

      state = ThemeSettings(
        celestialThemeMode: cMode,
        themeMode: mode,
        isAmoledBlack: isAmoled,
        wallpaper: wall,
        customWallpaperPath: effectivePath,
        wallpaperPosition: position,
        glassOpacity: parseDouble(
          'glass_opacity',
          defaults.glassOpacity,
          0.55,
          1.0,
        ),
        blurIntensity: parseDouble(
          'blur_intensity',
          defaults.blurIntensity,
          0.0,
          30.0,
        ),
        wallpaperOpacity: parseDouble(
          'wallpaper_opacity',
          defaults.wallpaperOpacity,
          0.0,
          1.0,
        ),
        vignetteIntensity: parseDouble(
          'vignette_intensity',
          defaults.vignetteIntensity,
          0.0,
          1.0,
        ),
        overlayDarkness: parseDouble(
          'overlay_darkness',
          defaults.overlayDarkness,
          0.0,
          0.95,
        ),
        wallpaperZoom: parseDouble(
          'wallpaper_zoom',
          defaults.wallpaperZoom,
          1.0,
          2.2,
        ),
        wallpaperFocusX: parseDouble(
          'wallpaper_focus_x',
          defaults.wallpaperFocusX,
          -1.0,
          1.0,
        ),
        wallpaperFocusY: parseDouble(
          'wallpaper_focus_y',
          defaults.wallpaperFocusY,
          -1.0,
          1.0,
        ),
        showInSidebar: parseBool(
          'wallpaper_show_sidebar',
          defaults.showInSidebar,
        ),
        showInMessageList: parseBool(
          'wallpaper_show_message_list',
          defaults.showInMessageList,
        ),
        showInReadingPane: parseBool(
          'wallpaper_show_reading_pane',
          defaults.showInReadingPane,
        ),
        showInSettings: parseBool(
          'wallpaper_show_settings',
          defaults.showInSettings,
        ),
        persistenceError: null,
      );
      _hasLoadedPersistedSettings = true;
    } catch (e) {
      debugPrint(
        '[ThemeSettingsNotifier] Failed to load persisted theme settings: $e',
      );
      state = state.copyWith(persistenceError: () => e.toString());
    } finally {
      _isLoadingPersistedSettings = false;
    }
  }

  Future<void> setCelestialThemeMode(CelestialThemeMode cMode) async {
    final flutterMode = switch (cMode) {
      CelestialThemeMode.light => ThemeMode.light,
      CelestialThemeMode.dark || CelestialThemeMode.amoled => ThemeMode.dark,
      CelestialThemeMode.system => ThemeMode.system,
    };
    final isAmoled = cMode == CelestialThemeMode.amoled;
    state = state.copyWith(
      celestialThemeMode: cMode,
      themeMode: flutterMode,
      isAmoledBlack: isAmoled,
      persistenceError: () => null,
    );
    await _persistSetting('theme_mode', cMode.name, 'theme');
  }

  Future<void> setThemeMode(ThemeMode mode) async {
    final cMode = switch (mode) {
      ThemeMode.light => CelestialThemeMode.light,
      ThemeMode.dark => CelestialThemeMode.dark,
      ThemeMode.system => CelestialThemeMode.system,
    };
    await setCelestialThemeMode(cMode);
  }

  Future<void> setAmoledBlack() async {
    await setCelestialThemeMode(CelestialThemeMode.amoled);
  }

  Future<void> setWallpaper(CelestialWallpaper wallpaper) async {
    state = state.copyWith(
      wallpaper: wallpaper,
      persistenceError: () => null,
    );
    await _persistSetting('wallpaper', wallpaper.name, 'wallpaper');
  }

  Future<void> setGlassOpacity(double opacity) async {
    final clamped = opacity.clamp(0.55, 1.0);
    state = state.copyWith(glassOpacity: clamped, persistenceError: () => null);
    await _persistSetting('glass_opacity', clamped.toString(), 'glass opacity');
  }

  Future<void> setBlurIntensity(double blur) async {
    final clamped = blur.clamp(0.0, 30.0);
    state = state.copyWith(
      blurIntensity: clamped,
      persistenceError: () => null,
    );
    await _persistSetting(
      'blur_intensity',
      clamped.toString(),
      'blur intensity',
    );
  }

  Future<void> setWallpaperOpacity(double opacity) async {
    final clamped = opacity.clamp(0.0, 1.0);
    state = state.copyWith(
      wallpaperOpacity: clamped,
      persistenceError: () => null,
    );
    await _persistSetting(
      'wallpaper_opacity',
      clamped.toString(),
      'wallpaper opacity',
    );
  }

  Future<void> setVignetteIntensity(double intensity) async {
    final clamped = intensity.clamp(0.0, 1.0);
    state = state.copyWith(
      vignetteIntensity: clamped,
      persistenceError: () => null,
    );
    await _persistSetting(
      'vignette_intensity',
      clamped.toString(),
      'vignette intensity',
    );
  }

  Future<void> setOverlayDarkness(double darkness) async {
    final clamped = darkness.clamp(0.0, 0.95);
    state = state.copyWith(
      overlayDarkness: clamped,
      persistenceError: () => null,
    );
    await _persistSetting(
      'overlay_darkness',
      clamped.toString(),
      'overlay darkness',
    );
  }

  Future<void> setWallpaperPosition(WallpaperPosition position) async {
    state = state.copyWith(
      wallpaperPosition: position,
      persistenceError: () => null,
    );
    await _persistSetting(
      'wallpaper_position',
      position.name,
      'wallpaper position',
    );
  }

  Future<void> applyWallpaperSettings(ThemeSettings next) async {
    final normalized = next.copyWith(
      isAmoledBlack: next.celestialThemeMode == CelestialThemeMode.amoled,
      persistenceError: () => null,
    );
    state = normalized;
    await _persistAllWallpaperFields(normalized);
  }

  Future<void> removeCustomWallpaper() async {
    final fallback = state.wallpaper == CelestialWallpaper.custom
        ? CelestialWallpaper.aurora
        : state.wallpaper;
    final next = state.copyWith(
      wallpaper: fallback,
      customWallpaperPath: () => null,
      persistenceError: () => null,
    );
    state = next;
    await _persistAllWallpaperFields(next);
  }

  Future<void> restoreDefaultAppearance() async {
    final defaults = ThemeSettings.defaultsFor(
      state.themeMode,
      celestialMode: state.celestialThemeMode,
    );
    state = defaults;
    await _persistSetting('theme_mode', defaults.celestialThemeMode.name, 'theme');
    await _persistAllWallpaperFields(defaults);
  }

  Future<void> _persistAllWallpaperFields(ThemeSettings s) async {
    try {
      await Future.wait([
        _repo.setSetting('wallpaper', s.wallpaper.name),
        _repo.setSetting('custom_wallpaper_path', s.customWallpaperPath ?? ''),
        _repo.setSetting('wallpaper_position', s.wallpaperPosition.name),
        _repo.setSetting('glass_opacity', s.glassOpacity.toString()),
        _repo.setSetting('blur_intensity', s.blurIntensity.toString()),
        _repo.setSetting('wallpaper_opacity', s.wallpaperOpacity.toString()),
        _repo.setSetting('vignette_intensity', s.vignetteIntensity.toString()),
        _repo.setSetting('overlay_darkness', s.overlayDarkness.toString()),
        _repo.setSetting('wallpaper_zoom', s.wallpaperZoom.toString()),
        _repo.setSetting('wallpaper_focus_x', s.wallpaperFocusX.toString()),
        _repo.setSetting('wallpaper_focus_y', s.wallpaperFocusY.toString()),
        _repo.setSetting('wallpaper_show_sidebar', s.showInSidebar.toString()),
        _repo.setSetting(
          'wallpaper_show_message_list',
          s.showInMessageList.toString(),
        ),
        _repo.setSetting(
          'wallpaper_show_reading_pane',
          s.showInReadingPane.toString(),
        ),
        _repo.setSetting(
          'wallpaper_show_settings',
          s.showInSettings.toString(),
        ),
      ]);
    } catch (e) {
      debugPrint(
        '[ThemeSettingsNotifier] Failed to persist wallpaper config: $e',
      );
      state = state.copyWith(
        persistenceError: () => 'Failed to save appearance settings: $e',
      );
      rethrow;
    }
  }

  Future<void> _persistSetting(String key, String value, String label) async {
    try {
      await _repo.setSetting(key, value);
    } catch (e) {
      debugPrint('[ThemeSettingsNotifier] Failed to persist $key: $e');
      state = state.copyWith(
        persistenceError: () => 'Failed to save $label: $e',
      );
      rethrow;
    }
  }
}

final themeSettingsProvider =
    NotifierProvider<ThemeSettingsNotifier, ThemeSettings>(
      ThemeSettingsNotifier.new,
    );
