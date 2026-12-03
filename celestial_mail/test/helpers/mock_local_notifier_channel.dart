import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void mockLocalNotifierChannel() {
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(const MethodChannel('local_notifier'), (
        call,
      ) async {
        switch (call.method) {
          case 'setup':
            return true;
          case 'notify':
          case 'close':
            return null;
          default:
            throw MissingPluginException(
              'Unexpected local_notifier method: ${call.method}',
            );
        }
      });
}
