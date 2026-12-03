import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/core/rust/native_mail_service.dart';

Future<void> testExecutable(FutureOr<void> Function() testMain) async {
  setUp(() async {
    final testStorage = await Directory.systemTemp.createTemp(
      'celestial_mail_test_storage_',
    );
    NativeMailService.instance.setStartupStoragePath(
      testStorage.path,
      persist: false,
    );
    addTearDown(() async {
      if (await testStorage.exists()) {
        await testStorage.delete(recursive: true);
      }
    });
  });
  await testMain();
}
