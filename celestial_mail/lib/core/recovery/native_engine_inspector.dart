import 'dart:ffi';
import 'dart:io';
import 'dart:typed_data';

class NativeEngineInspection {
  final String path;
  final String architecture;
  final List<String> missingSymbols;
  final List<String> missingDependencies;
  final bool hasAbiMarker;
  final String? error;

  const NativeEngineInspection({
    required this.path,
    required this.architecture,
    required this.missingSymbols,
    required this.missingDependencies,
    required this.hasAbiMarker,
    this.error,
  });

  bool get compatible =>
      error == null &&
      architecture == _currentArchitecture &&
      missingSymbols.isEmpty &&
      missingDependencies.isEmpty &&
      hasAbiMarker;

  static String get _currentArchitecture {
    if (Abi.current() == Abi.windowsArm64) return 'ARM64';
    if (Abi.current() == Abi.windowsX64) return 'x64';
    return Abi.current().toString();
  }
}

class NativeEngineInspector {
  const NativeEngineInspector._();

  static const abiMarker = 'celestial_abi_v1';
  static const requiredSymbols = <String>{
    'celestial_init',
    'celestial_init_recovery',
    'celestial_get_accounts',
    'celestial_get_messages',
    'celestial_create_local_archive_account',
    'celestial_migrate_storage',
    'celestial_backup_database',
    'celestial_export_cst_store',
    'celestial_validate_cst_store',
    'celestial_restore_cst_store',
    'celestial_migrate_to_cst',
    'celestial_restore_database',
    'celestial_add_account',
    'celestial_update_account',
    'celestial_remove_account',
    'celestial_test_connection',
    'celestial_test_saved_account',
    'celestial_sync_account',
    'celestial_measure_network_speed',
    'celestial_send_email',
    'celestial_get_folders',
    'celestial_get_mailbox_counts',
    'celestial_search_messages',
    'celestial_save_draft',
    'celestial_mark_read',
    'celestial_set_starred',
    'celestial_set_important',
    'celestial_move_message',
    'celestial_delete_message',
    'celestial_get_tags',
    'celestial_save_tag',
    'celestial_toggle_message_tag',
    'celestial_get_settings',
    'celestial_set_setting',
    'celestial_get_tasks',
    'celestial_save_task',
    'celestial_delete_task',
    'celestial_get_contacts',
    'celestial_save_contact',
    'celestial_delete_contact',
    'celestial_get_calendars',
    'celestial_save_calendar',
    'celestial_get_events',
    'celestial_save_event',
    'celestial_delete_event',
    'celestial_discover_account_config',
    'celestial_validate_account_config',
    'celestial_create_account_v2',
    'celestial_update_account_v2',
    'celestial_recover_cst_store',
    'celestial_list_cst_backups',
    'celestial_inspect_storage_layout',
    'celestial_migrate_storage_layout',
    'celestial_get_sync_performance_config',
    'celestial_set_sync_performance_config',
    'celestial_get_cleanup_policy',
    'celestial_set_cleanup_policy',
    'celestial_preview_cleanup_policy',
    'celestial_run_cleanup_policy',
    'celestial_get_messages_summary',
    'celestial_get_message_detail',
    'celestial_flush_cst',
    'celestial_cleanup_temp_files',
    'celestial_get_sync_progress',
    'celestial_cancel_sync',
    'celestial_start_idle_watchers',
    'celestial_poll_idle_updates',
    'celestial_import_folder',
    'celestial_import_messages_batch',
    'celestial_import_contacts_batch',
    'celestial_set_download_speed_limit',
    'celestial_fetch_message_body',
    'celestial_import_raw_mime_batch',
    'celestial_get_account_token',
    'celestial_free_string',
  };

  static Future<NativeEngineInspection> inspect(String path) async {
    return inspectSync(path);
  }

  static NativeEngineInspection inspectSync(String path) {
    try {
      final file = File(path);
      if (!file.existsSync()) {
        return NativeEngineInspection(
          path: path,
          architecture: 'Unknown',
          missingSymbols: requiredSymbols.toList()..sort(),
          missingDependencies: const [],
          hasAbiMarker: false,
          error: 'The selected DLL does not exist.',
        );
      }
      final bytes = file.readAsBytesSync();
      final pe = _PeImage(bytes);
      final architecture = switch (pe.machine) {
        0x8664 => 'x64',
        0xAA64 => 'ARM64',
        0x014c => 'x86',
        _ => 'Unknown (0x${pe.machine.toRadixString(16)})',
      };
      final exports = pe.exports();
      final imports = pe.imports();
      final availableDependencies = _dependencyDirectories(file.parent);
      final missingDependencies = imports.where((name) {
        final lower = name.toLowerCase();
        if (lower.startsWith('api-ms-win-') ||
            lower.startsWith('ext-ms-win-')) {
          return false;
        }
        return !availableDependencies.any(
          (directory) =>
              File('${directory.path}${Platform.pathSeparator}$name')
                  .existsSync(),
        );
      }).toList()..sort();
      return NativeEngineInspection(
        path: file.absolute.path,
        architecture: architecture,
        missingSymbols: requiredSymbols.difference(exports).toList()..sort(),
        missingDependencies: missingDependencies,
        hasAbiMarker: exports.contains(abiMarker),
      );
    } on FormatException catch (error) {
      return NativeEngineInspection(
        path: path,
        architecture: 'Unknown',
        missingSymbols: const [],
        missingDependencies: const [],
        hasAbiMarker: false,
        error: error.message,
      );
    } on FileSystemException catch (error) {
      return NativeEngineInspection(
        path: path,
        architecture: 'Unknown',
        missingSymbols: const [],
        missingDependencies: const [],
        hasAbiMarker: false,
        error: error.message,
      );
    }
  }

  static List<Directory> _dependencyDirectories(Directory dllDirectory) {
    final directories = <Directory>[dllDirectory];
    final windows = Platform.environment['WINDIR'];
    if (windows != null && windows.isNotEmpty) {
      directories.add(Directory('$windows\\System32'));
    }
    return directories;
  }
}

class _PeImage {
  final Uint8List bytes;
  late final ByteData _data = ByteData.sublistView(bytes);
  late final int machine;
  late final int _sectionCount;
  late final int _optionalHeaderOffset;
  late final int _optionalHeaderSize;
  late final List<_PeSection> _sections;

  _PeImage(this.bytes) {
    _require(
      bytes.length >= 0x40,
      'The file is too small to be a Windows PE DLL.',
    );
    _require(
      _u16(0) == 0x5a4d,
      'The selected file is not a Windows PE DLL (MZ signature missing).',
    );
    final peOffset = _u32(0x3c);
    _require(
      peOffset <= bytes.length - 24,
      'The PE header is outside the file.',
    );
    _require(
      _u32(peOffset) == 0x00004550,
      'The selected file has an invalid PE signature.',
    );
    machine = _u16(peOffset + 4);
    _sectionCount = _u16(peOffset + 6);
    _optionalHeaderSize = _u16(peOffset + 20);
    _optionalHeaderOffset = peOffset + 24;
    _require(
      _optionalHeaderOffset + _optionalHeaderSize <= bytes.length,
      'The PE optional header is truncated.',
    );
    final optionalMagic = _u16(_optionalHeaderOffset);
    _require(optionalMagic == 0x20b, 'The DLL is not a 64-bit PE image.');
    final sectionOffset = _optionalHeaderOffset + _optionalHeaderSize;
    _require(
      sectionOffset + _sectionCount * 40 <= bytes.length,
      'The PE section table is truncated.',
    );
    _sections = List.generate(_sectionCount, (index) {
      final offset = sectionOffset + index * 40;
      return _PeSection(
        virtualSize: _u32(offset + 8),
        virtualAddress: _u32(offset + 12),
        rawSize: _u32(offset + 16),
        rawOffset: _u32(offset + 20),
      );
    });
  }

  Set<String> exports() {
    final directoryOffset = _optionalHeaderOffset + 112;
    _require(_optionalHeaderSize >= 120, 'The PE export directory is missing.');
    final exportRva = _u32(directoryOffset);
    if (exportRva == 0) return const {};
    final exportOffset = _rvaToOffset(exportRva);
    final numberOfNames = _u32(exportOffset + 24);
    final namesRva = _u32(exportOffset + 32);
    final namesOffset = _rvaToOffset(namesRva);
    _require(numberOfNames <= 100000, 'The PE export table is invalid.');
    return List.generate(numberOfNames, (index) {
      final nameRva = _u32(namesOffset + index * 4);
      return _stringAtRva(nameRva);
    }).toSet();
  }

  List<String> imports() {
    final directoryOffset = _optionalHeaderOffset + 112 + 8;
    if (_optionalHeaderSize < 120) return const [];
    final importRva = _u32(directoryOffset);
    if (importRva == 0) return const [];
    final importsOffset = _rvaToOffset(importRva);
    final result = <String>[];
    for (var index = 0; index < 4096; index++) {
      final descriptor = importsOffset + index * 20;
      _require(
        descriptor + 20 <= bytes.length,
        'The PE import table is truncated.',
      );
      final nameRva = _u32(descriptor + 12);
      if (nameRva == 0) return result;
      result.add(_stringAtRva(nameRva));
    }
    throw const FormatException('The PE import table is invalid.');
  }

  int _rvaToOffset(int rva) {
    for (final section in _sections) {
      final size = section.rawSize > section.virtualSize
          ? section.rawSize
          : section.virtualSize;
      if (rva >= section.virtualAddress &&
          rva < section.virtualAddress + size) {
        final offset = section.rawOffset + rva - section.virtualAddress;
        _require(
          offset < bytes.length,
          'A PE directory points outside the file.',
        );
        return offset;
      }
    }
    if (rva < _optionalHeaderOffset + _optionalHeaderSize) return rva;
    throw const FormatException('A PE directory points to an invalid RVA.');
  }

  String _stringAtRva(int rva) {
    var offset = _rvaToOffset(rva);
    final start = offset;
    while (offset < bytes.length &&
        bytes[offset] != 0 &&
        offset - start < 4096) {
      offset++;
    }
    _require(
      offset < bytes.length && offset - start < 4096,
      'A PE string is invalid.',
    );
    return String.fromCharCodes(bytes.sublist(start, offset));
  }

  int _u16(int offset) {
    _require(
      offset >= 0 && offset + 2 <= bytes.length,
      'The PE file is truncated.',
    );
    return _data.getUint16(offset, Endian.little);
  }

  int _u32(int offset) {
    _require(
      offset >= 0 && offset + 4 <= bytes.length,
      'The PE file is truncated.',
    );
    return _data.getUint32(offset, Endian.little);
  }

  void _require(bool condition, String message) {
    if (!condition) throw FormatException(message);
  }
}

class _PeSection {
  final int virtualSize;
  final int virtualAddress;
  final int rawSize;
  final int rawOffset;

  const _PeSection({
    required this.virtualSize,
    required this.virtualAddress,
    required this.rawSize,
    required this.rawOffset,
  });
}
