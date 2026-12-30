import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'app.dart';
import 'core/rust/native_mail_service.dart';
import 'core/widgets/startup_window_controller.dart';

Future<void> main(List<String> args) async {
  WidgetsFlutterBinding.ensureInitialized();
  final recoveryMode = args.contains('--safe-recovery');
  for (final argument in args) {
    if (argument.startsWith('--storage-path=')) {
      NativeMailService.instance.setStartupStoragePath(
        argument.substring('--storage-path='.length),
        recoveryMode: recoveryMode,
      );
    }
  }

  // Configure the hidden native window before Flutter starts. On Windows the
  // runner shows it after Flutter's first frame, so the branded splash is the
  // first content the user sees.
  await StartupWindowController.instance.initialize();

  runApp(ProviderScope(child: CelestialMailApp(initialArgs: args)));
}
