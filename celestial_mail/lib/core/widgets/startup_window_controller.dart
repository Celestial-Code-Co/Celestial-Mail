import 'package:material_ui/material_ui.dart';
import 'package:window_manager/legacy.dart' as legacy;
import 'package:window_manager/window_manager.dart' as native;

enum StartupWindowMode { none, splash, error, main }

/// Coordinates the single native desktop window across splash, error recovery,
/// and the full CELESTIAL Mail workspace without spawning a second process.
class StartupWindowController {
  StartupWindowController._();

  static final StartupWindowController instance = StartupWindowController._();

  static const Size splashSize = Size(380, 236);
  static const Size errorSize = Size(480, 600);
  static const Size mainSize = Size(1440, 900);
  static const Size mainMinimumSize = Size(1100, 700);

  StartupWindowMode _currentMode = StartupWindowMode.none;
  StartupWindowMode? _queuedMode;
  Future<void>? _initialization;
  Future<void> _transitionQueue = Future<void>.value();

  StartupWindowMode get currentMode => _currentMode;

  /// Initializes the window API and configures the compact splash window
  /// without making the native window visible before Flutter paints a frame.
  Future<void> initialize() => _initialization ??= _initialize();

  Future<void> _initialize() async {
    try {
      // The compatibility bridge exposes awaited startup configuration calls.
      // ignore: deprecated_member_use
      await legacy.windowManager.ensureInitialized();
      await _applySplashMode();
      _currentMode = StartupWindowMode.splash;
    } catch (error) {
      debugPrint('StartupWindowController.initialize notice: $error');
    }
  }

  /// Resets mode tracking for tests.
  @visibleForTesting
  void resetForTest() {
    _currentMode = StartupWindowMode.none;
    _queuedMode = null;
    _initialization = null;
    _transitionQueue = Future<void>.value();
  }

  /// Configures the compact, centered, always-on-top splash window.
  Future<void> applySplashMode() => _transitionTo(StartupWindowMode.splash);

  /// Keeps the window compact and centered while allowing recovery dialogs
  /// (such as folder selection) to appear above it.
  Future<void> applyErrorMode() => _transitionTo(StartupWindowMode.error);

  /// Transitions the window to the full CELESTIAL Mail workspace once startup
  /// initialization has completed.
  Future<void> applyMainWindowMode() => _transitionTo(StartupWindowMode.main);

  Future<void> _transitionTo(StartupWindowMode mode) async {
    await initialize();

    if (_queuedMode == mode) {
      await _transitionQueue;
      return;
    }
    if (_queuedMode == null && _currentMode == mode) return;

    _queuedMode = mode;
    _transitionQueue = _transitionQueue.then((_) async {
      if (_queuedMode != mode) return;
      if (_currentMode == mode) {
        _queuedMode = null;
        return;
      }

      try {
        await _applyWindowMode(mode);
        _currentMode = mode;
      } catch (error) {
        debugPrint('StartupWindowController.$mode notice: $error');
      } finally {
        if (_queuedMode == mode) _queuedMode = null;
      }
    });

    await _transitionQueue;
  }

  Future<void> _applyWindowMode(StartupWindowMode mode) async {
    switch (mode) {
      case StartupWindowMode.none:
        return;
      case StartupWindowMode.splash:
        await _applySplashMode();
      case StartupWindowMode.error:
        await _applyErrorMode();
      case StartupWindowMode.main:
        await _applyMainWindowMode();
    }
  }

  Future<void> _applySplashMode() async {
    // ignore: deprecated_member_use
    final windowManager = legacy.windowManager;
    await windowManager.waitUntilReadyToShow(
      // ignore: deprecated_member_use
      const legacy.WindowOptions(
        size: splashSize,
        center: true,
        minimumSize: splashSize,
        alwaysOnTop: true,
        backgroundColor: Color(0xFF000000),
        skipTaskbar: true,
        title: 'CELESTIAL Mail',
      ),
    );
    await windowManager.setAsFrameless();
    await windowManager.setHasShadow(true);
    await windowManager.setResizable(false);
    await windowManager.setMaximizable(false);
    await windowManager.setMinimizable(false);
    native.WindowManager.instance.getCurrent()?.setCornerPreference(
      native.WindowCornerPreference.round,
    );
  }

  Future<void> _applyErrorMode() async {
    // ignore: deprecated_member_use
    final windowManager = legacy.windowManager;
    await windowManager.setTitle('CELESTIAL Mail');
    await windowManager.setBackgroundColor(const Color(0xFF000000));
    await windowManager.setAsFrameless();
    await windowManager.setHasShadow(true);
    await windowManager.setResizable(false);
    await windowManager.setMaximizable(false);
    await windowManager.setMinimizable(true);
    await windowManager.setAlwaysOnTop(false);
    await windowManager.setSkipTaskbar(false);
    await windowManager.setMinimumSize(errorSize);
    await windowManager.setSize(errorSize);
    await windowManager.center();
    native.WindowManager.instance.getCurrent()?.setCornerPreference(
      native.WindowCornerPreference.round,
    );
    await windowManager.show();
    await windowManager.focus();
  }

  Future<void> _applyMainWindowMode() async {
    // ignore: deprecated_member_use
    final windowManager = legacy.windowManager;
    await windowManager.setTitle('CELESTIAL Mail');
    native.WindowManager.instance.getCurrent()?.setFrameless(false);
    await windowManager.setTitleBarStyle(legacy.TitleBarStyle.hidden);
    await windowManager.setAlwaysOnTop(false);
    await windowManager.setSkipTaskbar(false);
    await windowManager.setResizable(true);
    await windowManager.setMaximizable(true);
    await windowManager.setMinimizable(true);
    await windowManager.setMinimumSize(mainMinimumSize);
    await windowManager.setSize(mainSize);
    await windowManager.center();
    await windowManager.show();
    await windowManager.focus();
  }
}
