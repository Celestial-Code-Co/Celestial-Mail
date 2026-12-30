import 'package:celestial_mail/core/widgets/startup_screen.dart';
import 'package:celestial_mail/core/widgets/startup_recovery_screen.dart';
import 'package:celestial_mail/core/widgets/startup_window_controller.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('compact splash renders AMOLED styling and dynamic stage text', (
    tester,
  ) async {
    for (final dpr in [1.0, 1.25, 1.5, 2.0]) {
      tester.view.physicalSize = Size(380 * dpr, 236 * dpr);
      tester.view.devicePixelRatio = dpr;
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });

      await tester.pumpWidget(
        const MaterialApp(
          home: StartupLoadingScreen(stage: 'Initializing mail engine...'),
        ),
      );
      await tester.pump();

      expect(find.text('CELESTIAL Mail'), findsOneWidget);
      expect(find.text('Initializing mail engine...'), findsOneWidget);
      expect(find.byType(LinearProgressIndicator), findsOneWidget);
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets('startup error screen exposes distinct recovery actions', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(480, 600);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });

    var retried = false;
    var repairRequested = false;
    var accountSetupOpened = false;
    const error = 'Existing mail data migration failed: databases differ.';

    await tester.pumpWidget(
      MaterialApp(
        home: StartupErrorScreen(
          error: error,
          onRetry: () => retried = true,
          onRepairEngine: () async => repairRequested = true,
          onOpenStorage: (_) async {},
          onActivateNativeEngine: (_) async {},
          onCreateLocalProfile: () async {},
          onCreateAccount: () => accountSetupOpened = true,
        ),
      ),
    );

    expect(find.text('Retry Startup'), findsOneWidget);
    expect(find.text('Repair Mail Engine'), findsOneWidget);
    expect(find.text('Locate Existing Mail Storage'), findsOneWidget);
    expect(find.text('Create New Mail Account'), findsOneWidget);

    await tester.ensureVisible(find.text('View Migration Details'));
    await tester.tap(find.text('View Migration Details'));
    await tester.pumpAndSettle();
    expect(find.text('Migration details'), findsOneWidget);
    expect(find.text(error), findsOneWidget);
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('Retry Startup'));
    await tester.tap(find.text('Retry Startup'));
    await tester.ensureVisible(find.text('Repair Mail Engine'));
    await tester.tap(find.text('Repair Mail Engine'));
    await tester.ensureVisible(find.text('Create New Mail Account'));
    await tester.tap(find.text('Create New Mail Account'));
    await tester.pump();

    expect(retried, isTrue);
    expect(repairRequested, isTrue);
    expect(accountSetupOpened, isTrue);
  });

  test('startup failures are categorized by their actual cause', () {
    expect(
      classifyStartupFailure('Native engine loading failure: DLL missing'),
      StartupFailureCategory.nativeEngineLoading,
    );
    expect(
      classifyStartupFailure(
        'Native engine compatibility failure: missing symbol',
      ),
      StartupFailureCategory.nativeDllCompatibility,
    );
    expect(
      classifyStartupFailure('SQLite init error: invalid database'),
      StartupFailureCategory.databaseOpening,
    );
    expect(
      classifyStartupFailure('Existing mail data migration failed'),
      StartupFailureCategory.storageMigration,
    );
    expect(
      classifyStartupFailure('Windows Credential Manager access failed'),
      StartupFailureCategory.credentialStorage,
    );
    expect(
      classifyStartupFailure('OAuth authentication failed'),
      StartupFailureCategory.accountAuthentication,
    );
  });

  test(
    'StartupWindowController tracks splash, error, and main modes',
    () async {
      final controller = StartupWindowController.instance;
      controller.resetForTest();
      expect(controller.currentMode, StartupWindowMode.none);

      await controller.applySplashMode();
      expect(controller.currentMode, StartupWindowMode.splash);

      await controller.applyErrorMode();
      expect(controller.currentMode, StartupWindowMode.error);

      await controller.applyMainWindowMode();
      expect(controller.currentMode, StartupWindowMode.main);
    },
  );
}
