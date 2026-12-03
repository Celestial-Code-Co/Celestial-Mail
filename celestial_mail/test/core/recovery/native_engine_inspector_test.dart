import 'dart:io';
import 'dart:typed_data';

import 'package:celestial_mail/core/recovery/native_engine_inspector.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('inspects malformed files without loading them', () async {
    final directory = await Directory.systemTemp.createTemp(
      'celestial-engine-inspector-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final file = File('${directory.path}\\not-an-engine.dll')
      ..writeAsStringSync('not a PE file');

    final inspection = await NativeEngineInspector.inspect(file.path);

    expect(inspection.compatible, isFalse);
    expect(inspection.error, contains('too small to be a Windows PE DLL'));
    expect(inspection.path, file.absolute.path);
  });

  final builtEngine = Platform.environment['CELESTIAL_TEST_ENGINE_DLL'];
  test(
    'accepts a built compatible engine and rejects a different architecture',
    () async {
      final path = builtEngine!;
      final valid = await NativeEngineInspector.inspect(path);
      expect(valid.compatible, isTrue, reason: valid.error);
      expect(valid.missingSymbols, isEmpty);
      expect(valid.missingDependencies, isEmpty);
      expect(valid.hasAbiMarker, isTrue);

      final directory = await Directory.systemTemp.createTemp(
        'celestial-engine-architecture-',
      );
      addTearDown(() => directory.delete(recursive: true));
      final bytes = await File(path).readAsBytes();
      final data = ByteData.sublistView(bytes);
      final peOffset = data.getUint32(0x3c, Endian.little);
      final currentMachine = data.getUint16(peOffset + 4, Endian.little);
      final otherMachine = currentMachine == 0x8664 ? 0xAA64 : 0x8664;
      data.setUint16(peOffset + 4, otherMachine, Endian.little);
      final changed = File('${directory.path}\\wrong-architecture.dll');
      await changed.writeAsBytes(bytes);

      final wrongArchitecture = await NativeEngineInspector.inspect(
        changed.path,
      );
      expect(wrongArchitecture.architecture, isNot(valid.architecture));
      expect(wrongArchitecture.compatible, isFalse);
    },
    skip: builtEngine == null ? 'requires a freshly built Rust DLL' : null,
  );
}
