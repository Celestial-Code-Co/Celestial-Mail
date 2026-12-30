import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';

import 'package:ffi/ffi.dart';
import 'package:material_ui/material_ui.dart';

import '../models/email_account.dart';
import '../models/email_folder.dart';
import '../models/email_message.dart';
import '../models/email_tag.dart';
import '../models/calendar_event.dart';
import '../models/contact.dart';
import '../models/sync_status.dart';
import '../recovery/native_engine_inspector.dart';

// Native function signatures (C types)
typedef _CelestialInitC = Pointer<Utf8> Function(Pointer<Utf8> storagePath);
typedef _CelestialInitDart = Pointer<Utf8> Function(Pointer<Utf8> storagePath);

typedef _CelestialGetAccountsC = Pointer<Utf8> Function();
typedef _CelestialGetAccountsDart = Pointer<Utf8> Function();
typedef _CelestialCreateArchiveC = Pointer<Utf8> Function();
typedef _CelestialCreateArchiveDart = Pointer<Utf8> Function();

typedef _CelestialAddAccountC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialAddAccountDart = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);

typedef _CelestialRemoveAccountC = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);
typedef _CelestialRemoveAccountDart = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);

typedef _CelestialSyncAccountC = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);
typedef _CelestialSyncAccountDart = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);

typedef _CelestialGetSyncDiagnosticsC = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);
typedef _CelestialGetSyncDiagnosticsDart = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);

typedef _CelestialSaveDraftC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveDraftDart = Pointer<Utf8> Function(Pointer<Utf8> payload);

typedef _CelestialGetFoldersC = Pointer<Utf8> Function(Pointer<Utf8> accountId);
typedef _CelestialGetFoldersDart = Pointer<Utf8> Function(
  Pointer<Utf8> accountId,
);

typedef _CelestialGetMailboxCountsC = Pointer<Utf8> Function();
typedef _CelestialGetMailboxCountsDart = Pointer<Utf8> Function();

typedef _CelestialGetMessagesC = Pointer<Utf8> Function(
  Pointer<Utf8> folderId,
  Uint32 limit,
  Uint32 offset,
);
typedef _CelestialGetMessagesDart = Pointer<Utf8> Function(
  Pointer<Utf8> folderId,
  int limit,
  int offset,
);

typedef _CelestialSearchMessagesC = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);
typedef _CelestialSearchMessagesDart = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);

typedef _CelestialMarkReadC = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  Int32 isRead,
);
typedef _CelestialMarkReadDart = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  int isRead,
);

typedef _CelestialSetStarredC = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  Int32 isStarred,
);
typedef _CelestialSetStarredDart = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  int isStarred,
);

typedef _CelestialSetImportantC = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  Int32 isImportant,
);
typedef _CelestialSetImportantDart = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  int isImportant,
);

typedef _CelestialMoveMessageC = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  Pointer<Utf8> targetFolderId,
);
typedef _CelestialMoveMessageDart = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
  Pointer<Utf8> targetFolderId,
);

typedef _CelestialDeleteMessageC = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
);
typedef _CelestialDeleteMessageDart = Pointer<Utf8> Function(
  Pointer<Utf8> messageId,
);

typedef _CelestialUpdateAccountC = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);
typedef _CelestialUpdateAccountDart = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);

typedef _CelestialGetTagsC = Pointer<Utf8> Function();
typedef _CelestialGetTagsDart = Pointer<Utf8> Function();

typedef _CelestialSaveTagC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveTagDart = Pointer<Utf8> Function(Pointer<Utf8> payload);

typedef _CelestialToggleMessageTagC = Pointer<Utf8> Function(
  Pointer<Utf8> msgId,
  Pointer<Utf8> tagId,
);
typedef _CelestialToggleMessageTagDart = Pointer<Utf8> Function(
  Pointer<Utf8> msgId,
  Pointer<Utf8> tagId,
);

typedef _CelestialGetSettingsC = Pointer<Utf8> Function();
typedef _CelestialGetSettingsDart = Pointer<Utf8> Function();

typedef _CelestialSetSettingC = Pointer<Utf8> Function(
  Pointer<Utf8> key,
  Pointer<Utf8> val,
);
typedef _CelestialSetSettingDart = Pointer<Utf8> Function(
  Pointer<Utf8> key,
  Pointer<Utf8> val,
);

typedef _CelestialGetOAuthClientSecretC = Pointer<Utf8> Function(
  Pointer<Utf8> key,
);
typedef _CelestialGetOAuthClientSecretDart = Pointer<Utf8> Function(
  Pointer<Utf8> key,
);
typedef _CelestialSetOAuthClientSecretC = Pointer<Utf8> Function(
  Pointer<Utf8> key,
  Pointer<Utf8> secret,
);
typedef _CelestialSetOAuthClientSecretDart = Pointer<Utf8> Function(
  Pointer<Utf8> key,
  Pointer<Utf8> secret,
);

typedef _CelestialSetDownloadSpeedLimitC = Pointer<Utf8> Function(
  Uint64 bytesPerSec,
);
typedef _CelestialSetDownloadSpeedLimitDart = Pointer<Utf8> Function(
  int bytesPerSec,
);

typedef _CelestialGetTasksC = Pointer<Utf8> Function();
typedef _CelestialGetTasksDart = Pointer<Utf8> Function();

typedef _CelestialSaveTaskC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveTaskDart = Pointer<Utf8> Function(Pointer<Utf8> payload);

typedef _CelestialDeleteTaskC = Pointer<Utf8> Function(Pointer<Utf8> id);
typedef _CelestialDeleteTaskDart = Pointer<Utf8> Function(Pointer<Utf8> id);

typedef _CelestialGetContactsC = Pointer<Utf8> Function();
typedef _CelestialGetContactsDart = Pointer<Utf8> Function();

typedef _CelestialSaveContactC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveContactDart = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);

typedef _CelestialDeleteContactC = Pointer<Utf8> Function(Pointer<Utf8> id);
typedef _CelestialDeleteContactDart = Pointer<Utf8> Function(Pointer<Utf8> id);

typedef _CelestialGetCalendarsC = Pointer<Utf8> Function();
typedef _CelestialGetCalendarsDart = Pointer<Utf8> Function();

typedef _CelestialSaveCalendarC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveCalendarDart = Pointer<Utf8> Function(
  Pointer<Utf8> payload,
);

typedef _CelestialGetEventsC = Pointer<Utf8> Function(
  Int64 startTs,
  Int64 endTs,
);
typedef _CelestialGetEventsDart = Pointer<Utf8> Function(
  int startTs,
  int endTs,
);

typedef _CelestialSaveEventC = Pointer<Utf8> Function(Pointer<Utf8> payload);
typedef _CelestialSaveEventDart = Pointer<Utf8> Function(Pointer<Utf8> payload);

typedef _CelestialDeleteEventC = Pointer<Utf8> Function(Pointer<Utf8> id);
typedef _CelestialDeleteEventDart = Pointer<Utf8> Function(Pointer<Utf8> id);

typedef _CelestialFreeStringC = Void Function(Pointer<Utf8> ptr);
typedef _CelestialFreeStringDart = void Function(Pointer<Utf8> ptr);
typedef _CelestialAbiVersionC = Uint32 Function();
typedef _CelestialAbiVersionDart = int Function();

final class _Uint64Value extends Struct {
  @Uint64()
  external int value;
}

typedef _GetDiskFreeSpaceExWC = Int32 Function(
  Pointer<Utf16> directory,
  Pointer<_Uint64Value> freeBytesAvailable,
  Pointer<_Uint64Value> totalBytes,
  Pointer<_Uint64Value> totalFreeBytes,
);
typedef _GetDiskFreeSpaceExWDart = int Function(
  Pointer<Utf16> directory,
  Pointer<_Uint64Value> freeBytesAvailable,
  Pointer<_Uint64Value> totalBytes,
  Pointer<_Uint64Value> totalFreeBytes,
);

// Win32 OPENFILENAMEW struct for native file picker without external plugins
final class _OpenFileNameW extends Struct {
  @Uint32()
  external int lStructSize;
  external Pointer<Void> hwndOwner;
  external Pointer<Void> hInstance;
  external Pointer<Utf16> lpstrFilter;
  external Pointer<Utf16> lpstrCustomFilter;
  @Uint32()
  external int nMaxCustFilter;
  @Uint32()
  external int nFilterIndex;
  external Pointer<Utf16> lpstrFile;
  @Uint32()
  external int nMaxFile;
  external Pointer<Utf16> lpstrFileTitle;
  @Uint32()
  external int nMaxFileTitle;
  external Pointer<Utf16> lpstrInitialDir;
  external Pointer<Utf16> lpstrTitle;
  @Uint32()
  external int flags;
  @Uint16()
  external int nFileOffset;
  @Uint16()
  external int nFileExtension;
  external Pointer<Utf16> lpstrDefExt;
  @IntPtr()
  external int lCustData;
  external Pointer<Void> lpfnHook;
  external Pointer<Utf16> lpTemplateName;
  external Pointer<Void> pvReserved;
  @Uint32()
  external int dwReserved;
  @Uint32()
  external int flagsEx;
}

typedef _GetOpenFileNameWC = Int32 Function(Pointer<_OpenFileNameW> lpofn);
typedef _GetOpenFileNameWDart = int Function(Pointer<_OpenFileNameW> lpofn);

final class _BrowseInfoW extends Struct {
  external Pointer<Void> hwndOwner;
  external Pointer<Void> pidlRoot;
  external Pointer<Utf16> pszDisplayName;
  external Pointer<Utf16> lpszTitle;
  @Uint32()
  external int ulFlags;
  external Pointer<Void> lpfn;
  @IntPtr()
  external int lParam;
  @Int32()
  external int iImage;
}

typedef _BrowseForFolderWC = Pointer<Void> Function(
  Pointer<_BrowseInfoW> browseInfo,
);
typedef _BrowseForFolderWDart = Pointer<Void> Function(
  Pointer<_BrowseInfoW> browseInfo,
);
typedef _GetPathFromIdListWC = Int32 Function(
  Pointer<Void> itemIdList,
  Pointer<Utf16> path,
);
typedef _GetPathFromIdListWDart = int Function(
  Pointer<Void> itemIdList,
  Pointer<Utf16> path,
);
typedef _CoTaskMemFreeC = Void Function(Pointer<Void> memory);
typedef _CoTaskMemFreeDart = void Function(Pointer<Void> memory);
typedef _ReplaceFileWC = Int32 Function(
  Pointer<Utf16> replacedFile,
  Pointer<Utf16> replacementFile,
  Pointer<Utf16> backupFile,
  Uint32 flags,
  Pointer<Void> exclude,
  Pointer<Void> reserved,
);
typedef _ReplaceFileWDart = int Function(
  Pointer<Utf16> replacedFile,
  Pointer<Utf16> replacementFile,
  Pointer<Utf16> backupFile,
  int flags,
  Pointer<Void> exclude,
  Pointer<Void> reserved,
);
typedef _GetLastErrorC = Uint32 Function();
typedef _GetLastErrorDart = int Function();

/// Top-level helper to invoke a 1-arg Rust FFI function off the UI thread.
Map<String, dynamic> _invokeNativeInIsolate(
  String dllPath,
  String symbolName,
  String arg,
) {
  final lib = DynamicLibrary.open(dllPath);
  final fn = lib
      .lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
        symbolName,
      );
  final freeFn = lib
      .lookupFunction<_CelestialFreeStringC, _CelestialFreeStringDart>(
        'celestial_free_string',
      );
  final argPtr = arg.toNativeUtf8();
  try {
    final resPtr = fn(argPtr);
    if (resPtr == nullptr) {
      return {'success': false, 'error': 'Null native pointer returned'};
    }
    try {
      return jsonDecode(resPtr.toDartString()) as Map<String, dynamic>;
    } finally {
      freeFn(resPtr);
    }
  } finally {
    malloc.free(argPtr);
  }
}

Map<String, dynamic> _invokeZeroArgInIsolate(
  String dllPath,
  String symbolName,
) {
  final lib = DynamicLibrary.open(dllPath);
  final fn = lib
      .lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
        symbolName,
      );
  final freeFn = lib
      .lookupFunction<_CelestialFreeStringC, _CelestialFreeStringDart>(
        'celestial_free_string',
      );
  final resPtr = fn();
  if (resPtr == nullptr) {
    return {'success': false, 'error': 'Null native pointer returned'};
  }
  try {
    return jsonDecode(resPtr.toDartString()) as Map<String, dynamic>;
  } finally {
    freeFn(resPtr);
  }
}

Map<String, dynamic> _invokeGetMessagesInIsolate(
  String dllPath,
  String symbolName,
  String folderId,
  int limit,
  int offset,
) {
  final lib = DynamicLibrary.open(dllPath);
  final fn = lib
      .lookupFunction<_CelestialGetMessagesC, _CelestialGetMessagesDart>(
        symbolName,
      );
  final freeFn = lib
      .lookupFunction<_CelestialFreeStringC, _CelestialFreeStringDart>(
        'celestial_free_string',
      );
  final fldPtr = folderId.toNativeUtf8();
  try {
    final resPtr = fn(fldPtr, limit, offset);
    if (resPtr == nullptr) {
      return {'success': false, 'error': 'Null native pointer returned'};
    }
    try {
      return jsonDecode(resPtr.toDartString()) as Map<String, dynamic>;
    } finally {
      freeFn(resPtr);
    }
  } finally {
    malloc.free(fldPtr);
  }
}

Future<Map<String, dynamic>> _runZeroArgOffThread(
  String dllPath,
  String symbolName,
) {
  return Isolate.run(() => _invokeZeroArgInIsolate(dllPath, symbolName));
}

Future<Map<String, dynamic>> _runNativeOffThread(
  String dllPath,
  String symbolName,
  String arg,
) {
  return Isolate.run(() => _invokeNativeInIsolate(dllPath, symbolName, arg));
}

class StorageUsage {
  final String root;
  final int databaseBytes;
  final int attachmentBytes;
  final int availableBytes;

  const StorageUsage({
    required this.root,
    required this.databaseBytes,
    required this.attachmentBytes,
    required this.availableBytes,
  });
}

class RawMimeImportResult {
  final int inserted;
  final int skipped;
  final int failed;
  final List<String> errors;

  const RawMimeImportResult({
    required this.inserted,
    required this.skipped,
    required this.failed,
    required this.errors,
  });
}

Future<Map<String, dynamic>> _runGetMessagesOffThread(
  String dllPath,
  String folderId,
  int limit,
  int offset, {
  String symbolName = 'celestial_get_messages',
}) {
  return Isolate.run(
    () => _invokeGetMessagesInIsolate(
      dllPath,
      symbolName,
      folderId,
      limit,
      offset,
    ),
  );
}

/// Native FFI interface connecting Dart to the Rust mail engine (`celestial_mail_engine.dll`).
class NativeMailService {
  static final NativeMailService instance = NativeMailService._();
  NativeMailService._();

  DynamicLibrary? _lib;
  String? _resolvedDllPath;
  String? _lastAttemptedDllPath;
  String? _manualDllPath;
  bool _isInitialized = false;
  String? _startupStoragePath;
  bool _startupRecoveryMode = false;
  bool _persistStartupStoragePath = true;

  late _CelestialInitDart _initFn;
  late _CelestialInitDart _initRecoveryFn;
  late _CelestialGetAccountsDart _getAccountsFn;
  _CelestialGetAccountsDart? _testCloseFn;
  late _CelestialCreateArchiveDart _createLocalArchiveFn;
  late _CelestialAddAccountDart _addAccountFn;
  late _CelestialUpdateAccountDart _updateAccountFn;
  late _CelestialRemoveAccountDart _removeAccountFn;
  late _CelestialGetFoldersDart _getFoldersFn;
  late _CelestialGetMailboxCountsDart _getMailboxCountsFn;
  late _CelestialSearchMessagesDart _searchMessagesFn;
  late _CelestialSaveDraftDart _saveDraftFn;
  late _CelestialMarkReadDart _markReadFn;
  late _CelestialSetStarredDart _setStarredFn;
  late _CelestialSetImportantDart _setImportantFn;
  late _CelestialMoveMessageDart _moveMessageFn;
  late _CelestialDeleteMessageDart _deleteMessageFn;
  late _CelestialGetTagsDart _getTagsFn;
  late _CelestialSaveTagDart _saveTagFn;
  late _CelestialToggleMessageTagDart _toggleMessageTagFn;
  late _CelestialGetSettingsDart _getSettingsFn;
  late _CelestialSetSettingDart _setSettingFn;
  late _CelestialGetOAuthClientSecretDart _getOAuthClientSecretFn;
  late _CelestialSetOAuthClientSecretDart _setOAuthClientSecretFn;
  late _CelestialGetTasksDart _getTasksFn;
  late _CelestialSaveTaskDart _saveTaskFn;
  late _CelestialDeleteTaskDart _deleteTaskFn;
  late _CelestialGetContactsDart _getContactsFn;
  late _CelestialSaveContactDart _saveContactFn;
  late _CelestialDeleteContactDart _deleteContactFn;
  late _CelestialGetCalendarsDart _getCalendarsFn;
  late _CelestialSaveCalendarDart _saveCalendarFn;
  late _CelestialGetEventsDart _getEventsFn;
  late _CelestialSaveEventDart _saveEventFn;
  late _CelestialDeleteEventDart _deleteEventFn;
  late _CelestialGetAccountsDart _getSyncProgressFn;
  _CelestialGetSyncDiagnosticsDart? _getSyncDiagnosticsFn;
  late _CelestialSyncAccountDart _cancelSyncFn;
  late _CelestialGetAccountsDart _startIdleWatchersFn;
  late _CelestialGetAccountsDart _pollIdleUpdatesFn;
  late _CelestialSyncAccountDart _importFolderFn;
  late _CelestialSyncAccountDart _importMessagesBatchFn;
  late _CelestialSyncAccountDart _importContactsBatchFn;
  late _CelestialSetDownloadSpeedLimitDart _setDownloadSpeedLimitFn;
  _CelestialSyncAccountDart? _createFolderFn;
  _CelestialSyncAccountDart? _renameFolderFn;
  _CelestialSyncAccountDart? _deleteFolderFn;
  _CelestialSyncAccountDart? _moveFolderFn;
  _CelestialSetStarredDart? _setFolderFavoriteFn;
  _CelestialMoveMessageDart? _copyMessageFn;
  _CelestialSyncAccountDart? _moveMessagesBatchFn;
  _CelestialSyncAccountDart? _copyMessagesBatchFn;
  _CelestialGetAccountsDart? _getRulesFn;
  _CelestialSyncAccountDart? _saveRuleFn;
  _CelestialSyncAccountDart? _deleteRuleFn;
  _CelestialSyncAccountDart? _reorderRulesFn;
  _CelestialSyncAccountDart? _applyRulesFn;
  _CelestialGetAccountsDart? _getUpdateStatusFn;
  _CelestialSyncAccountDart? _setUpdateChannelFn;
  _CelestialSyncAccountDart? _setUpdateAutoCheckFn;
  _CelestialGetAccountsDart? _checkForUpdatesFn;
  _CelestialGetAccountsDart? _downloadUpdateFn;
  _CelestialGetAccountsDart? _cancelUpdateDownloadFn;
  _CelestialGetAccountsDart? _deferUpdateFn;
  _CelestialSyncAccountDart? _installUpdateFn;
  late _CelestialFreeStringDart _freeStringFn;
  String? _storageRoot;
  String? _storagePointerPath;

  bool get isReady => _isInitialized && _lib != null;
  bool get isEngineLoaded => _lib != null;
  String? get storageRoot => _storageRoot;
  String? _defaultDocumentsStoragePath({required bool checkLegacyExisting}) {
    if (!Platform.isWindows) return null;
    final realDocs = resolveWindowsDocumentsDirectory();
    final visiblePath = (realDocs != null && realDocs.isNotEmpty)
        ? '$realDocs\\CELESTIAL Mail'
        : null;
    final userProfile = Platform.environment['USERPROFILE'];
    final legacyPath = (userProfile != null && userProfile.isNotEmpty)
        ? '$userProfile\\Documents\\CELESTIAL Mail'
        : null;

    if (visiblePath != null && Directory(visiblePath).existsSync()) {
      return visiblePath;
    }
    if (checkLegacyExisting &&
        legacyPath != null &&
        Directory(legacyPath).existsSync()) {
      return legacyPath;
    }
    return visiblePath ?? legacyPath;
  }

  String? get visibleDocumentsStoragePath {
    if (!Platform.isWindows) return null;
    final realDocs = resolveWindowsDocumentsDirectory();
    if (realDocs == null || realDocs.isEmpty) return null;
    return '$realDocs\\CELESTIAL Mail';
  }

  static String? resolveWindowsDocumentsDirectory() {
    if (!Platform.isWindows) return null;
    try {
      final shell32 = DynamicLibrary.open('shell32.dll');
      final shGetFolderPath = shell32.lookupFunction<
          Int32 Function(
            IntPtr hwnd,
            Int32 csidl,
            IntPtr hToken,
            Uint32 dwFlags,
            Pointer<Utf16> pszPath,
          ),
          int Function(
            int hwnd,
            int csidl,
            int hToken,
            int dwFlags,
            Pointer<Utf16> pszPath,
          )>('SHGetFolderPathW');
      final buf = calloc<Uint16>(260);
      try {
        final hr = shGetFolderPath(0, 0x0005, 0, 0, buf.cast<Utf16>());
        if (hr == 0) {
          final resolved = buf.cast<Utf16>().toDartString().trim();
          if (resolved.isNotEmpty) return resolved;
        }
      } finally {
        calloc.free(buf);
      }
    } catch (_) {}
    final userProfile = Platform.environment['USERPROFILE'];
    if (userProfile != null && userProfile.isNotEmpty) {
      return '$userProfile\\Documents';
    }
    return null;
  }

  String? get expectedStoragePath {
    if (_storageRoot != null) return _storageRoot;
    if (!Platform.isWindows) return null;
    final appData = Platform.environment['APPDATA'];
    final pointer = appData == null
        ? null
        : File('$appData\\CelestialMail\\storage_location.txt');
    if (pointer != null && pointer.existsSync()) {
      final value = pointer.readAsStringSync().trim();
      if (value.isNotEmpty) return value;
    }
    return _defaultDocumentsStoragePath(checkLegacyExisting: true);
  }

  String? get nativeEnginePath =>
      _resolvedDllPath ?? _lastAttemptedDllPath ?? _manualDllPath;
  bool get startupRecoveryMode => _startupRecoveryMode;

  _CelestialSyncAccountDart? _lookup1(String symbol) {
    try {
      return _lib
          ?.lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
            symbol,
          );
    } on ArgumentError {
      return null;
    }
  }

  _CelestialGetAccountsDart? _lookup0(String symbol) {
    try {
      return _lib
          ?.lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
            symbol,
          );
    } on ArgumentError {
      return null;
    }
  }

  _CelestialMoveMessageDart? _lookup2(String symbol) {
    try {
      return _lib
          ?.lookupFunction<_CelestialMoveMessageC, _CelestialMoveMessageDart>(
            symbol,
          );
    } on ArgumentError {
      return null;
    }
  }

  _CelestialSetStarredDart? _lookup1Int(String symbol) {
    try {
      return _lib
          ?.lookupFunction<_CelestialSetStarredC, _CelestialSetStarredDart>(
            symbol,
          );
    } on ArgumentError {
      return null;
    }
  }

  void setStartupStoragePath(
    String path, {
    bool persist = true,
    bool recoveryMode = false,
  }) {
    if (path.trim().isEmpty) {
      throw ArgumentError.value(path, 'path', 'Storage path cannot be empty.');
    }
    _startupStoragePath = path;
    _persistStartupStoragePath = persist;
    _startupRecoveryMode = recoveryMode;
  }

  String? get recoverableExistingStoragePath {
    if (!Platform.isWindows) return null;
    final appData = Platform.environment['APPDATA'];
    if (appData != null && appData.isNotEmpty) {
      final pointer = File('$appData\\CelestialMail\\storage_location.txt');
      if (pointer.existsSync()) {
        final configured = pointer.readAsStringSync().trim();
        if (configured.isNotEmpty && Directory(configured).existsSync()) {
          return Directory(configured).absolute.path;
        }
      }
      final legacyPath = '$appData\\CelestialMail';
      if (Directory(legacyPath).existsSync()) return legacyPath;
    }
    final docsCandidate = _defaultDocumentsStoragePath(checkLegacyExisting: true);
    if (docsCandidate != null && Directory(docsCandidate).existsSync()) {
      return docsCandidate;
    }
    return null;
  }

  Future<void> _bindLibrary() async {
    if (_lib != null) return;

    final exeName = Platform.resolvedExecutable
        .split(Platform.pathSeparator)
        .last
        .toLowerCase();
    final exeDir = File(Platform.resolvedExecutable).parent.path;

    final isDesktopApp = exeName == 'celestial_mail.exe';
    final bundledDll = File(
      '$exeDir${Platform.pathSeparator}celestial_mail_engine.dll',
    );
    final devCandidates =
        <File>[
          File(r'..\rust\target\release\celestial_mail_engine.dll'),
          File(r'..\rust\target\debug\celestial_mail_engine.dll'),
          File(r'..\..\rust\target\release\celestial_mail_engine.dll'),
          File(r'..\..\rust\target\debug\celestial_mail_engine.dll'),
          File(
            r'C:\Projects\Celestial Mail\rust\target\release\celestial_mail_engine.dll',
          ),
          File(
            r'C:\Projects\Celestial Mail\rust\target\debug\celestial_mail_engine.dll',
          ),
          File('celestial_mail_engine.dll'),
          File(r'build\windows\x64\runner\Release\celestial_mail_engine.dll'),
          File(r'build\windows\x64\runner\Debug\celestial_mail_engine.dll'),
        ].where((f) => f.existsSync()).toList()..sort(
          (a, b) => b.statSync().modified.compareTo(a.statSync().modified),
        );
    final appData = Platform.environment['APPDATA'];
    final overrideFile = appData == null
        ? null
        : File('$appData\\CelestialMail\\native_engine_path.txt');
    final hashFile = appData == null
        ? null
        : File('$appData\\CelestialMail\\native_engine_sha256.txt');
    final configuredPath =
        _manualDllPath ??
        (overrideFile != null && overrideFile.existsSync()
            ? overrideFile.readAsStringSync().trim()
            : null);
    if (configuredPath != null && configuredPath.isNotEmpty) {
      final expectedHash = hashFile != null && hashFile.existsSync()
          ? hashFile.readAsStringSync().trim().toLowerCase()
          : '';
      if (expectedHash.isEmpty ||
          expectedHash != await _fileSha256(configuredPath)) {
        throw StateError(
          'Native engine compatibility failure: the previously validated DLL has changed since activation. Repair it again or install a compatible CELESTIAL Mail build.',
        );
      }
      final inspection = NativeEngineInspector.inspectSync(configuredPath);
      if (!inspection.compatible) {
        throw StateError(
          'Native engine compatibility failure: the previously validated DLL is now incompatible: ${_describeEngineInspection(inspection)}',
        );
      }
    }
    final manualPath = configuredPath;
    final candidateFiles = manualPath != null
        ? <File>[File(manualPath)]
        : isDesktopApp
        ? <File>[bundledDll]
        : devCandidates;
    String? lastOpenError;

    for (final file in candidateFiles) {
      if (!file.existsSync()) continue;
      final path = file.absolute.path;
      _lastAttemptedDllPath = path;
      try {
        _lib = DynamicLibrary.open(path);
        _resolvedDllPath = path;
        debugPrint('[NativeMailService] Successfully loaded: $path');
        break;
      } catch (error) {
        lastOpenError = '$path: $error';
      }
    }

    if (_lib == null) {
      if (candidateFiles.every((file) => !file.existsSync())) {
        if (manualPath != null) {
          throw StateError(
            'Native engine loading failure: the previously validated DLL at "$manualPath" is missing. Restore it or install a compatible CELESTIAL Mail build.',
          );
        }
        throw StateError(
          'Native engine loading failure: celestial_mail_engine.dll was not found. Checked: ${candidateFiles.map((file) => file.absolute.path).join(', ')}',
        );
      }
      throw StateError(
        'Native engine loading failure: Windows could not load the native mail engine. $lastOpenError',
      );
    }

    try {
      final abiVersion = _lib!
          .lookupFunction<_CelestialAbiVersionC, _CelestialAbiVersionDart>(
            NativeEngineInspector.abiMarker,
          )();
      if (abiVersion != 1) {
        throw StateError(
          'Unsupported native mail engine ABI version $abiVersion (expected 1).',
        );
      }
      _initFn = _lib!.lookupFunction<_CelestialInitC, _CelestialInitDart>(
        'celestial_init',
      );
      _initRecoveryFn = _lib!
          .lookupFunction<_CelestialInitC, _CelestialInitDart>(
            'celestial_init_recovery',
          );
      _getAccountsFn = _lib!
          .lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
            'celestial_get_accounts',
          );
      _testCloseFn = _lookup0('celestial_test_close');
      _createLocalArchiveFn = _lib!
          .lookupFunction<
            _CelestialCreateArchiveC,
            _CelestialCreateArchiveDart
          >('celestial_create_local_archive_account');
      _addAccountFn = _lib!
          .lookupFunction<_CelestialAddAccountC, _CelestialAddAccountDart>(
            'celestial_add_account',
          );
      _updateAccountFn = _lib!
          .lookupFunction<
            _CelestialUpdateAccountC,
            _CelestialUpdateAccountDart
          >('celestial_update_account');
      _removeAccountFn = _lib!
          .lookupFunction<
            _CelestialRemoveAccountC,
            _CelestialRemoveAccountDart
          >('celestial_remove_account');
      _getFoldersFn = _lib!
          .lookupFunction<_CelestialGetFoldersC, _CelestialGetFoldersDart>(
            'celestial_get_folders',
          );
      _getMailboxCountsFn = _lib!
          .lookupFunction<
            _CelestialGetMailboxCountsC,
            _CelestialGetMailboxCountsDart
          >('celestial_get_mailbox_counts');
      _searchMessagesFn = _lib!
          .lookupFunction<
            _CelestialSearchMessagesC,
            _CelestialSearchMessagesDart
          >('celestial_search_messages');
      _saveDraftFn = _lib!
          .lookupFunction<_CelestialSaveDraftC, _CelestialSaveDraftDart>(
            'celestial_save_draft',
          );
      _markReadFn = _lib!
          .lookupFunction<_CelestialMarkReadC, _CelestialMarkReadDart>(
            'celestial_mark_read',
          );
      _setStarredFn = _lib!
          .lookupFunction<_CelestialSetStarredC, _CelestialSetStarredDart>(
            'celestial_set_starred',
          );
      _setImportantFn = _lib!
          .lookupFunction<_CelestialSetImportantC, _CelestialSetImportantDart>(
            'celestial_set_important',
          );
      _moveMessageFn = _lib!
          .lookupFunction<_CelestialMoveMessageC, _CelestialMoveMessageDart>(
            'celestial_move_message',
          );
      _deleteMessageFn = _lib!
          .lookupFunction<
            _CelestialDeleteMessageC,
            _CelestialDeleteMessageDart
          >('celestial_delete_message');
      _getTagsFn = _lib!
          .lookupFunction<_CelestialGetTagsC, _CelestialGetTagsDart>(
            'celestial_get_tags',
          );
      _saveTagFn = _lib!
          .lookupFunction<_CelestialSaveTagC, _CelestialSaveTagDart>(
            'celestial_save_tag',
          );
      _toggleMessageTagFn = _lib!
          .lookupFunction<
            _CelestialToggleMessageTagC,
            _CelestialToggleMessageTagDart
          >('celestial_toggle_message_tag');
      _getSettingsFn = _lib!
          .lookupFunction<_CelestialGetSettingsC, _CelestialGetSettingsDart>(
            'celestial_get_settings',
          );
      _setSettingFn = _lib!
          .lookupFunction<_CelestialSetSettingC, _CelestialSetSettingDart>(
            'celestial_set_setting',
          );
      _getOAuthClientSecretFn = _lib!
          .lookupFunction<
            _CelestialGetOAuthClientSecretC,
            _CelestialGetOAuthClientSecretDart
          >('celestial_get_oauth_client_secret');
      _setOAuthClientSecretFn = _lib!
          .lookupFunction<
            _CelestialSetOAuthClientSecretC,
            _CelestialSetOAuthClientSecretDart
          >('celestial_set_oauth_client_secret');
      _createFolderFn = _lookup1('celestial_create_folder');
      _renameFolderFn = _lookup1('celestial_rename_folder');
      _deleteFolderFn = _lookup1('celestial_delete_folder');
      _moveFolderFn = _lookup1('celestial_move_folder');
      _setFolderFavoriteFn = _lookup1Int('celestial_set_folder_favorite');
      _copyMessageFn = _lookup2('celestial_copy_message');
      _moveMessagesBatchFn = _lookup1('celestial_move_messages_batch');
      _copyMessagesBatchFn = _lookup1('celestial_copy_messages_batch');
      _getRulesFn = _lookup0('celestial_get_rules');
      _saveRuleFn = _lookup1('celestial_save_rule');
      _deleteRuleFn = _lookup1('celestial_delete_rule');
      _reorderRulesFn = _lookup1('celestial_reorder_rules');
      _applyRulesFn = _lookup1('celestial_apply_rules');
      _getUpdateStatusFn = _lookup0('celestial_get_update_status');
      _setUpdateChannelFn = _lookup1('celestial_set_update_channel');
      _setUpdateAutoCheckFn = _lookup1('celestial_set_update_auto_check');
      _checkForUpdatesFn = _lookup0('celestial_check_for_updates');
      _downloadUpdateFn = _lookup0('celestial_download_update');
      _cancelUpdateDownloadFn = _lookup0('celestial_cancel_update_download');
      _deferUpdateFn = _lookup0('celestial_defer_update');
      _installUpdateFn = _lookup1('celestial_install_update');
      _getTasksFn = _lib!
          .lookupFunction<_CelestialGetTasksC, _CelestialGetTasksDart>(
            'celestial_get_tasks',
          );
      _saveTaskFn = _lib!
          .lookupFunction<_CelestialSaveTaskC, _CelestialSaveTaskDart>(
            'celestial_save_task',
          );
      _deleteTaskFn = _lib!
          .lookupFunction<_CelestialDeleteTaskC, _CelestialDeleteTaskDart>(
            'celestial_delete_task',
          );
      _getContactsFn = _lib!
          .lookupFunction<_CelestialGetContactsC, _CelestialGetContactsDart>(
            'celestial_get_contacts',
          );
      _saveContactFn = _lib!
          .lookupFunction<_CelestialSaveContactC, _CelestialSaveContactDart>(
            'celestial_save_contact',
          );
      _deleteContactFn = _lib!
          .lookupFunction<
            _CelestialDeleteContactC,
            _CelestialDeleteContactDart
          >('celestial_delete_contact');
      _getCalendarsFn = _lib!
          .lookupFunction<_CelestialGetCalendarsC, _CelestialGetCalendarsDart>(
            'celestial_get_calendars',
          );
      _saveCalendarFn = _lib!
          .lookupFunction<_CelestialSaveCalendarC, _CelestialSaveCalendarDart>(
            'celestial_save_calendar',
          );
      _getEventsFn = _lib!
          .lookupFunction<_CelestialGetEventsC, _CelestialGetEventsDart>(
            'celestial_get_events',
          );
      _saveEventFn = _lib!
          .lookupFunction<_CelestialSaveEventC, _CelestialSaveEventDart>(
            'celestial_save_event',
          );
      _deleteEventFn = _lib!
          .lookupFunction<_CelestialDeleteEventC, _CelestialDeleteEventDart>(
            'celestial_delete_event',
          );
      _getSyncProgressFn = _lib!
          .lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
            'celestial_get_sync_progress',
          );
      try {
        _getSyncDiagnosticsFn = _lib!
            .lookupFunction<
              _CelestialGetSyncDiagnosticsC,
              _CelestialGetSyncDiagnosticsDart
            >('celestial_get_sync_diagnostics');
      } on ArgumentError catch (e) {
        _getSyncDiagnosticsFn = null;
        debugPrint(
          '[NativeMailService] Sync diagnostics are unavailable in this native engine: $e',
        );
      }
      _cancelSyncFn = _lib!
          .lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
            'celestial_cancel_sync',
          );
      _startIdleWatchersFn = _lib!
          .lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
            'celestial_start_idle_watchers',
          );
      _pollIdleUpdatesFn = _lib!
          .lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
            'celestial_poll_idle_updates',
          );
      _importFolderFn = _lib!
          .lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
            'celestial_import_folder',
          );
      _importMessagesBatchFn = _lib!
          .lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
            'celestial_import_messages_batch',
          );
      _importContactsBatchFn = _lib!
          .lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
            'celestial_import_contacts_batch',
          );
      _setDownloadSpeedLimitFn = _lib!
          .lookupFunction<
            _CelestialSetDownloadSpeedLimitC,
            _CelestialSetDownloadSpeedLimitDart
          >('celestial_set_download_speed_limit');
      _freeStringFn = _lib!
          .lookupFunction<_CelestialFreeStringC, _CelestialFreeStringDart>(
            'celestial_free_string',
          );
    } catch (e) {
      final path = _resolvedDllPath;
      _lib = null;
      _resolvedDllPath = null;
      debugPrint('[NativeMailService] Symbol binding failed for $path: $e');
      throw StateError(
        'Native engine compatibility failure: DLL at "$path" is incompatible or stale: $e',
      );
    }
  }

  Future<NativeEngineInspection> inspectNativeEngine(String path) =>
      NativeEngineInspector.inspect(path);

  Future<void> activateValidatedNativeEngine(
    String path, {
    bool locallyBuilt = false,
  }) async {
    final inspection = await NativeEngineInspector.inspect(path);
    if (!inspection.compatible) {
      throw StateError(
        'The selected native engine is incompatible: ${_describeEngineInspection(inspection)}',
      );
    }
    if (!locallyBuilt && !await _hasTrustedSignature(path)) {
      throw StateError(
        'The selected DLL is not trusted. Only use a locally rebuilt engine or a DLL with a valid Windows Authenticode signature.',
      );
    }
    if (_isInitialized) {
      throw StateError(
        'The current mail engine is already initialized. Restart CELESTIAL Mail before switching native DLLs.',
      );
    }
    _manualDllPath = File(path).absolute.path;
    final appData = Platform.environment['APPDATA'];
    if (appData != null && appData.isNotEmpty) {
      final directory = Directory('$appData\\CelestialMail')
        ..createSync(recursive: true);
      final digest = await _fileSha256(_manualDllPath!);
      await File('${directory.path}\\native_engine_path.txt')
          .writeAsString(_manualDllPath!, flush: true);
      await File('${directory.path}\\native_engine_sha256.txt')
          .writeAsString(digest, flush: true);
    }
    _lib = null;
    _resolvedDllPath = null;
    await _bindLibrary();
  }

  Future<String> _fileSha256(String path) async {
    final result = await Process.run('powershell.exe', [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      "Get-FileHash -LiteralPath '${path.replaceAll("'", "''")}' -Algorithm SHA256 | ForEach-Object { \$_.Hash }",
    ], runInShell: false);
    if (result.exitCode != 0) {
      throw StateError(
        'Windows could not verify the native DLL file hash: ${result.stderr}',
      );
    }
    final digest = result.stdout.toString().trim().toLowerCase();
    if (!RegExp(r'^[0-9a-f]{64}$').hasMatch(digest)) {
      throw StateError('Windows returned an invalid SHA-256 hash for the DLL.');
    }
    return digest;
  }

  Future<String> repairNativeEngine() async {
    if (!Platform.isWindows) {
      throw UnsupportedError(
        'Native engine repair is currently supported on Windows only.',
      );
    }
    final previousDllPath = _lastAttemptedDllPath ?? _resolvedDllPath;
    final rustDirectory = _findRustSourceDirectory();
    if (rustDirectory == null) {
      throw StateError(
        'Rust engine source was not found. Install a compatible CELESTIAL Mail Windows build, then retry.',
      );
    }
    final version = await Process.run(
      'cargo',
      const ['--version'],
      workingDirectory: rustDirectory.path,
      runInShell: true,
    );
    if (version.exitCode != 0) {
      throw StateError(
        'Rust build tools are unavailable. Install Rust and the Visual Studio C++ build tools, or install a compatible CELESTIAL Mail build. ${version.stderr}',
      );
    }
    final build = await Process.run(
      'cargo',
      const ['build', '--release', '--lib'],
      workingDirectory: rustDirectory.path,
      runInShell: true,
    );
    if (build.exitCode != 0) {
      throw StateError(
        'The Rust mail engine could not be rebuilt. Install a compatible application build.\n${build.stderr}',
      );
    }
    final builtDll = File(
      '${rustDirectory.path}\\target\\release\\celestial_mail_engine.dll',
    );
    final builtInspection = await NativeEngineInspector.inspect(builtDll.path);
    if (!builtInspection.compatible) {
      throw StateError(
        'The Rust build output failed native DLL validation: ${_describeEngineInspection(builtInspection)}',
      );
    }

    final appData = Platform.environment['APPDATA'];
    if (appData == null || appData.isEmpty) {
      throw StateError(
        'Windows APPDATA is unavailable; a verified repair copy cannot be staged.',
      );
    }
    final stagingDirectory = Directory('$appData\\CelestialMail\\EngineRepair');
    await stagingDirectory.create(recursive: true);
    final stagedDll = File(
      '${stagingDirectory.path}\\celestial_mail_engine-${DateTime.now().millisecondsSinceEpoch}.dll',
    );
    await builtDll.copy(stagedDll.path);
    final stagedInspection = await NativeEngineInspector.inspect(
      stagedDll.path,
    );
    if (!stagedInspection.compatible) {
      await stagedDll.delete();
      throw StateError(
        'The staged engine DLL failed validation; the existing DLL was left unchanged. ${_describeEngineInspection(stagedInspection)}',
      );
    }
    await activateValidatedNativeEngine(stagedDll.path, locallyBuilt: true);
    final replacement = await _replaceInstalledEngine(
      previousDllPath,
      stagedDll,
    );
    return 'Verified Rust engine rebuilt and activated from ${stagedDll.path}. $replacement';
  }

  Future<String> _replaceInstalledEngine(
    String? targetPath,
    File verifiedDll,
  ) async {
    if (targetPath == null) {
      return 'No previous installed DLL was identified; its contents were not changed.';
    }
    final target = File(targetPath);
    if (!await target.exists() ||
        target.absolute.path.toLowerCase() ==
            verifiedDll.absolute.path.toLowerCase()) {
      return 'No replaceable installed DLL was found; the verified staged copy remains active.';
    }
    final suffix = DateTime.now().millisecondsSinceEpoch;
    final replacement = File('${target.path}.celestial-repair-$suffix.dll');
    final backup = File('${target.path}.backup-$suffix');
    try {
      await verifiedDll.copy(replacement.path);
      final stagedInspection = await NativeEngineInspector.inspect(
        replacement.path,
      );
      if (!stagedInspection.compatible) {
        await replacement.delete();
        return 'The installed copy was not replaced because its temporary copy failed validation. The verified staged engine remains active.';
      }
      if (!await _replaceFileAtomically(target, replacement, backup)) {
        return 'Windows did not allow replacing the installed DLL while this application is running. The verified staged engine remains active and the previous DLL is unchanged.';
      }
      final installedInspection = await NativeEngineInspector.inspect(
        target.path,
      );
      if (!installedInspection.compatible) {
        final failedCopy = File('${target.path}.failed-$suffix');
        final restored = await _replaceFileAtomically(
          target,
          backup,
          failedCopy,
        );
        if (!restored) {
          return 'The replaced DLL failed post-copy verification. Automatic rollback could not complete; the original DLL backup remains at ${backup.path}.';
        }
        return 'The replaced DLL failed post-copy verification and was rolled back to the preserved backup.';
      }
      return 'The installed DLL was verified after replacement. Previous DLL backup: ${backup.path}.';
    } on FileSystemException catch (error) {
      if (await replacement.exists()) await replacement.delete();
      return 'The installed DLL could not be replaced safely: $error. The verified staged engine remains active; the original DLL was not intentionally removed.';
    }
  }

  Future<bool> _replaceFileAtomically(
    File target,
    File replacement,
    File backup,
  ) async {
    final replaceFile = DynamicLibrary.open('kernel32.dll')
        .lookupFunction<_ReplaceFileWC, _ReplaceFileWDart>('ReplaceFileW');
    final getLastError = DynamicLibrary.open('kernel32.dll')
        .lookupFunction<_GetLastErrorC, _GetLastErrorDart>('GetLastError');
    final targetPath = target.path.toNativeUtf16();
    final replacementPath = replacement.path.toNativeUtf16();
    final backupPath = backup.path.toNativeUtf16();
    try {
      final result = replaceFile(
        targetPath,
        replacementPath,
        backupPath,
        0,
        nullptr,
        nullptr,
      );
      if (result != 0) return true;
      debugPrint(
        '[NativeMailService] ReplaceFileW failed with Windows error ${getLastError()} for ${target.path}',
      );
      return false;
    } finally {
      calloc.free(targetPath);
      calloc.free(replacementPath);
      calloc.free(backupPath);
    }
  }

  Future<bool> _hasTrustedSignature(String path) async {
    final escapedPath = path.replaceAll("'", "''");
    final script =
        "\$signature = Get-AuthenticodeSignature -LiteralPath '$escapedPath'; Write-Output \$signature.Status";
    final result = await Process.run('powershell.exe', [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      script,
    ], runInShell: false);
    if (result.exitCode != 0) {
      throw StateError(
        'Windows could not verify the selected DLL signature: ${result.stderr}',
      );
    }
    return result.stdout.toString().trim() == 'Valid';
  }

  Directory? _findRustSourceDirectory() {
    final candidates = <Directory>[];
    var current = Directory.current.absolute;
    for (var depth = 0; depth < 8; depth++) {
      candidates.add(Directory('${current.path}\\rust'));
      final parent = current.parent;
      if (parent.path == current.path) break;
      current = parent;
    }
    current = File(Platform.resolvedExecutable).parent.absolute;
    for (var depth = 0; depth < 8; depth++) {
      candidates.add(Directory('${current.path}\\rust'));
      final parent = current.parent;
      if (parent.path == current.path) break;
      current = parent;
    }
    for (final directory in candidates) {
      if (File('${directory.path}\\Cargo.toml').existsSync()) return directory;
    }
    return null;
  }

  String _describeEngineInspection(NativeEngineInspection inspection) {
    final details = <String>[
      'architecture ${inspection.architecture}',
      if (!inspection.hasAbiMarker)
        'missing ${NativeEngineInspector.abiMarker}',
      if (inspection.missingSymbols.isNotEmpty)
        'missing exports: ${inspection.missingSymbols.join(', ')}',
      if (inspection.missingDependencies.isNotEmpty)
        'missing dependencies: ${inspection.missingDependencies.join(', ')}',
      if (inspection.error != null) inspection.error!,
    ];
    return details.join('; ');
  }

  /// Opens native Windows file selection dialog for supported wallpaper images.
  Future<String?> pickImageFile({
    String title = 'Select Wallpaper Image',
  }) async {
    return pickLocalFile(
      title: title,
      filter: 'Image Files (*.png;*.jpg;*.jpeg;*.webp)\u0000*.png;*.jpg;*.jpeg;*.webp\u0000All Files (*.*)\u0000*.*\u0000\u0000',
    );
  }

  /// Opens native Windows file selection dialog and returns the selected local file path.
  Future<String?> pickLocalFile({
    String title = 'Select a file',
    String? filter,
  }) async {
    if (!Platform.isWindows) return null;
    return Isolate.run(() {
      final comdlg = DynamicLibrary.open('comdlg32.dll');
      final getOpenFileName = comdlg
          .lookupFunction<_GetOpenFileNameWC, _GetOpenFileNameWDart>(
            'GetOpenFileNameW',
          );

      final ofn = calloc<_OpenFileNameW>();
      final fileBuf = calloc<Uint16>(4096);
      final titlePtr = title.toNativeUtf16();
      final filterPtr = filter?.toNativeUtf16();
      try {
        ofn.ref.lStructSize = sizeOf<_OpenFileNameW>();
        ofn.ref.lpstrFile = fileBuf.cast<Utf16>();
        ofn.ref.nMaxFile = 4096;
        ofn.ref.lpstrTitle = titlePtr;
        if (filterPtr != null) {
          ofn.ref.lpstrFilter = filterPtr;
          ofn.ref.nFilterIndex = 1;
        }
        ofn.ref.flags =
            0x00000800 |
            0x00001000 |
            0x00000008; // PATHMUSTEXIST | FILEMUSTEXIST | NOCHANGEDIR

        final ok = getOpenFileName(ofn);
        if (ok == 0) return null;
        return fileBuf.cast<Utf16>().toDartString();
      } finally {
        if (filterPtr != null) calloc.free(filterPtr);
        calloc.free(titlePtr);
        calloc.free(fileBuf);
        calloc.free(ofn);
      }
    });
  }

  /// Opens the native Windows folder picker and returns the selected directory.
  Future<String?> pickLocalDirectory() async {
    if (!Platform.isWindows) return null;
    return Isolate.run(() {
      final shell = DynamicLibrary.open('shell32.dll');
      final browseForFolder = shell
          .lookupFunction<_BrowseForFolderWC, _BrowseForFolderWDart>(
            'SHBrowseForFolderW',
          );
      final getPath = shell
          .lookupFunction<_GetPathFromIdListWC, _GetPathFromIdListWDart>(
            'SHGetPathFromIDListW',
          );
      final coTaskMemFree = DynamicLibrary.open('ole32.dll')
          .lookupFunction<_CoTaskMemFreeC, _CoTaskMemFreeDart>('CoTaskMemFree');

      final info = calloc<_BrowseInfoW>();
      final displayName = calloc<Uint16>(32768);
      final path = calloc<Uint16>(32768);
      final title = 'Select a mail data folder'.toNativeUtf16();
      Pointer<Void> itemIdList = nullptr;
      try {
        info.ref.pszDisplayName = displayName.cast<Utf16>();
        info.ref.lpszTitle = title;
        info.ref.ulFlags = 0x0001 | 0x0040;
        itemIdList = browseForFolder(info);
        if (itemIdList == nullptr) return null;
        if (getPath(itemIdList, path.cast<Utf16>()) == 0) {
          throw StateError(
            'Windows could not resolve the selected folder path.',
          );
        }
        return path.cast<Utf16>().toDartString();
      } finally {
        if (itemIdList != nullptr) coTaskMemFree(itemIdList);
        calloc.free(title);
        calloc.free(path);
        calloc.free(displayName);
        calloc.free(info);
      }
    });
  }

  /// Opens a saved local file (e.g., downloaded attachment) using the default Windows shell association.
  Future<bool> openLocalFile(String filePath) async {
    if (!Platform.isWindows || filePath.trim().isEmpty) return false;
    final file = File(filePath);
    if (!await file.exists()) return false;
    await Process.start('cmd', [
      '/c',
      'start',
      '',
      file.path,
    ], runInShell: false);
    return true;
  }

  Future<void> init({
    String? customStoragePath,
    bool persistCustomStoragePath = false,
    bool? recoveryMode,
  }) async {
    if (_isInitialized) return;

    await _bindLibrary();

    final String storagePath;
    String? pointerPath;
    if (Platform.isWindows) {
      final appData = Platform.environment['APPDATA'];
      if (appData != null && appData.isNotEmpty) {
        pointerPath = '$appData\\CelestialMail\\storage_location.txt';
      }
    }
    if (customStoragePath != null) {
      storagePath = customStoragePath;
    } else if (_startupStoragePath != null) {
      storagePath = _startupStoragePath!;
    } else if (Platform.isWindows) {
      final userProfile = Platform.environment['USERPROFILE'];
      if (userProfile == null || userProfile.isEmpty) {
        throw StateError(
          'Windows USERPROFILE is unavailable; storage location cannot be resolved safely.',
        );
      }
      final pointer = pointerPath == null ? null : File(pointerPath);
      if (pointer != null && pointer.existsSync()) {
        final configuredPath = pointer.readAsStringSync().trim();
        if (configuredPath.isEmpty) {
          throw StateError(
            'The saved storage location is empty. Choose a valid data directory before starting.',
          );
        }
        if (!Directory(configuredPath).existsSync()) {
          throw StateError(
            'The saved storage location "$configuredPath" is unavailable. Reconnect its drive or restore the original folder before starting.',
          );
        }
        storagePath = configuredPath;
      } else {
        final resolvedDefault = _defaultDocumentsStoragePath(
          checkLegacyExisting: true,
        );
        if (resolvedDefault == null || resolvedDefault.isEmpty) {
          throw StateError(
            'Unable to resolve a Windows Documents folder for local storage.',
          );
        }
        storagePath = resolvedDefault;
      }
    } else {
      storagePath = Directory.current.path;
    }

    Directory(storagePath).createSync(recursive: true);
    _storageRoot = Directory(storagePath).absolute.path;
    _storagePointerPath = pointerPath;

    final pathPtr = storagePath.toNativeUtf8();
    try {
      final resPtr =
          (recoveryMode ?? (persistCustomStoragePath || _startupRecoveryMode))
          ? _initRecoveryFn(pathPtr)
          : _initFn(pathPtr);
      final response = _parseResponse(resPtr);
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Engine init failed');
      }
      _isInitialized = true;
      if ((persistCustomStoragePath ||
              (_startupStoragePath != null && _persistStartupStoragePath)) &&
          pointerPath != null) {
        try {
          final pointer = File(pointerPath);
          await pointer.parent.create(recursive: true);
          await pointer.writeAsString(_storageRoot!, flush: true);
        } catch (e) {
          debugPrint(
            '[NativeMailService] Storage opened, but its location could not be saved for the next launch: $e',
          );
        }
      }
      debugPrint(
        '[NativeMailService] Native engine initialized at: $storagePath',
      );
    } finally {
      malloc.free(pathPtr);
    }
  }

  Future<void> closeForTesting() async {
    if (!_isInitialized) return;
    final closeFn = _testCloseFn;
    if (closeFn == null) {
      throw StateError('Native engine does not support test cleanup.');
    }
    _parseAndValidate(closeFn(), 'Failed to close native test engine');
  }

  Future<List<String>> knownProfilePaths() async {
    final appData = Platform.environment['APPDATA'];
    if (appData == null || appData.isEmpty) return const [];
    final registry = File('$appData\\CelestialMail\\profiles.txt');
    final profiles = <String>{};
    if (await registry.exists()) {
      profiles.addAll(
        (await registry.readAsLines())
            .map((path) => path.trim())
            .where((path) => path.isNotEmpty),
      );
    }
    if (_storageRoot != null) profiles.add(_storageRoot!);
    final existing = <String>[];
    for (final path in profiles) {
      if (await Directory(path).exists()) existing.add(path);
    }
    return existing;
  }

  Future<void> restartWithStoragePath(
    String path, {
    bool recoveryMode = false,
  }) async {
    final directory = Directory(path);
    if (!await directory.exists()) {
      throw StateError(
        'The selected profile directory is not available: $path',
      );
    }
    await Process.start(Platform.resolvedExecutable, [
      '--storage-path=${directory.absolute.path}',
      if (recoveryMode) '--safe-recovery',
    ], mode: ProcessStartMode.detached);
    exit(0);
  }

  Future<StorageUsage> getStorageUsage() async {
    final root = _storageRoot;
    if (root == null) {
      throw StateError('The mail engine storage location is not initialized.');
    }
    var databaseBytes = 0;
    final pointerFile = File(
      '$root${Platform.pathSeparator}Data${Platform.pathSeparator}.cst_active_path',
    );
    var cstPath =
        '$root${Platform.pathSeparator}Data${Platform.pathSeparator}celestial_mail.cst';
    if (await pointerFile.exists()) {
      final pointed = (await pointerFile.readAsString()).trim();
      if (pointed.isNotEmpty && pointed.toLowerCase().endsWith('.cst')) {
        cstPath = pointed;
      }
    }
    for (final path in [cstPath, '$cstPath.bak']) {
      final file = File(path);
      if (await file.exists()) databaseBytes += await file.length();
    }
    if (databaseBytes == 0) {
      final dbPath =
          '$root${Platform.pathSeparator}Data${Platform.pathSeparator}celestial_mail.db';
      for (final suffix in ['', '-wal', '-shm']) {
        final file = File('$dbPath$suffix');
        if (await file.exists()) databaseBytes += await file.length();
      }
    }
    final attachmentsDirectory = Directory(
      '$root${Platform.pathSeparator}Attachments',
    );
    var attachmentBytes = 0;
    if (await attachmentsDirectory.exists()) {
      await for (final entity in attachmentsDirectory.list(
        recursive: true,
        followLinks: false,
      )) {
        if (entity is File) attachmentBytes += await entity.length();
      }
    }
    final winApi = DynamicLibrary.open('kernel32.dll');
    final getFreeSpace = winApi
        .lookupFunction<_GetDiskFreeSpaceExWC, _GetDiskFreeSpaceExWDart>(
          'GetDiskFreeSpaceExW',
        );
    final pathPtr = root.toNativeUtf16();
    final freeBytes = calloc<_Uint64Value>();
    final totalBytes = calloc<_Uint64Value>();
    final totalFreeBytes = calloc<_Uint64Value>();
    try {
      final ok = getFreeSpace(pathPtr, freeBytes, totalBytes, totalFreeBytes);
      if (ok == 0) {
        throw StateError('Windows could not determine free space for "$root".');
      }
      return StorageUsage(
        root: root,
        databaseBytes: databaseBytes,
        attachmentBytes: attachmentBytes,
        availableBytes: freeBytes.ref.value,
      );
    } finally {
      calloc.free(pathPtr);
      calloc.free(freeBytes);
      calloc.free(totalBytes);
      calloc.free(totalFreeBytes);
    }
  }

  Future<String> migrateStorage(String destination) async {
    if (!_isInitialized || _resolvedDllPath == null) {
      throw StateError(
        'Initialize the mail engine before changing storage location.',
      );
    }
    final result = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_migrate_storage',
      destination,
    );
    if (result['success'] != true) {
      throw StateError(
        result['error']?.toString() ?? 'Storage migration failed.',
      );
    }
    final newRoot = result['data']?.toString();
    if (newRoot == null || newRoot.isEmpty) {
      throw StateError('Storage migration returned no destination path.');
    }
    final pointerPath = _storagePointerPath;
    if (pointerPath != null) {
      final file = File(pointerPath);
      await file.parent.create(recursive: true);
      await file.writeAsString(newRoot, flush: true);
    }
    _storageRoot = Directory(newRoot).absolute.path;
    return newRoot;
  }

  Future<String> backupDatabase() async {
    final root = _storageRoot;
    if (root == null || _resolvedDllPath == null) {
      throw StateError('The mail engine storage location is not initialized.');
    }
    final stamp = DateTime.now().toIso8601String().replaceAll(':', '-');
    final path =
        '$root${Platform.pathSeparator}Backups${Platform.pathSeparator}celestial_mail_$stamp.db';
    final result = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_backup_database',
      path,
    );
    if (result['success'] != true) {
      throw StateError(
        result['error']?.toString() ?? 'Database backup failed.',
      );
    }
    return result['data']?.toString() ?? path;
  }

  Future<String> restoreDatabase(String sourcePath) async {
    if (!_isInitialized || _resolvedDllPath == null) {
      throw StateError(
        'Initialize the mail engine before restoring a database.',
      );
    }
    final result = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_restore_database',
      sourcePath,
    );
    if (result['success'] != true) {
      throw StateError(
        result['error']?.toString() ?? 'Database restore failed.',
      );
    }
    return result['data']?.toString() ?? '';
  }

  Future<void> openStorageFolder() async {
    final root = _storageRoot;
    if (!Platform.isWindows || root == null) {
      throw StateError(
        'Opening the storage folder is only supported on Windows.',
      );
    }
    final dir = Directory(root);
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }
    await Process.start('explorer.exe', [dir.absolute.path], runInShell: false);
  }

  /// Removes all connected accounts and their stored credentials, closes the
  /// native database, and deletes all local storage folders (`Data`,
  /// `Attachments`, `Downloads`, `Imports`, `Exports`, `Backups`).
  Future<void> resetAllData() async {
    final root = _storageRoot;
    if (!_isInitialized || root == null) {
      throw StateError('The mail engine storage location is not initialized.');
    }

    final accounts = await getAccounts();
    for (final account in accounts) {
      await removeAccount(account.id);
    }

    await closeForTesting();
    _isInitialized = false;

    const folders = [
      'Data',
      'Attachments',
      'Downloads',
      'Imports',
      'Exports',
      'Backups',
    ];
    for (final folder in folders) {
      final dir = Directory('$root${Platform.pathSeparator}$folder');
      if (await dir.exists()) {
        await dir.delete(recursive: true);
      }
    }
  }

  Future<List<EmailAccount>> getAccounts() async {
    if (!_isInitialized) await init();

    final resPtr = _getAccountsFn();
    final response = _parseResponse(resPtr);

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to retrieve accounts');
    }

    final list = response['data'] as List<dynamic>? ?? [];
    final accounts = <EmailAccount>[];
    for (final item in list) {
      final map = item as Map<String, dynamic>;
      final account = _mapAccountRecord(map);
      final folders = await getFolders(account.id);
      accounts.add(account.copyWith(folders: folders));
    }
    return accounts;
  }

  Future<EmailAccount> addAccount({
    required String email,
    required String displayName,
    required String password,
    String? providerType,
    String? incomingProtocol,
    String authMode = 'password',
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  }) async {
    if (!_isInitialized) await init();

    final payload = {
      'email': email.trim(),
      'display_name': displayName.trim(),
      'password': password,
      'provider_type': providerType,
      'incoming_protocol': incomingProtocol ?? 'imap',
      'auth_mode': authMode,
      'imap_host': imapHost,
      'imap_port': imapPort,
      'imap_ssl': imapSsl ?? true,
      'smtp_host': smtpHost,
      'smtp_port': smtpPort,
      'smtp_ssl': smtpSsl ?? true,
    };

    final payloadPtr = jsonEncode(payload).toNativeUtf8();
    try {
      final resPtr = _addAccountFn(payloadPtr);
      final response = _parseResponse(resPtr);

      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to add account');
      }

      final map = response['data'] as Map<String, dynamic>;
      final account = _mapAccountRecord(map);
      final folders = await getFolders(account.id);
      return account.copyWith(folders: folders);
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> removeAccount(String accountId) async {
    if (!_isInitialized) await init();

    final idPtr = accountId.toNativeUtf8();
    try {
      final resPtr = _removeAccountFn(idPtr);
      final response = _parseResponse(resPtr);
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to delete account');
      }
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<Map<String, dynamic>> discoverAccountConfig({
    required String email,
    String preferredProtocol = 'imap',
  }) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_discover_account_config',
      jsonEncode({
        'email': email.trim(),
        'preferred_protocol': preferredProtocol,
      }),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Server discovery failed');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<Map<String, dynamic>> validateAccountConfig(
    Map<String, dynamic> payload,
  ) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_validate_account_config',
      jsonEncode(payload),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Connection validation failed');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<EmailAccount> createAccountV2(Map<String, dynamic> payload) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_create_account_v2',
      jsonEncode(payload),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to create account');
    }
    final map = Map<String, dynamic>.from(response['data'] as Map);
    final account = _mapAccountRecord(map);
    final folders = await getFolders(account.id);
    return account.copyWith(folders: folders);
  }

  Future<EmailAccount> updateAccountV2(Map<String, dynamic> payload) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_update_account_v2',
      jsonEncode(payload),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to update account');
    }
    return _mapAccountRecord(
      Map<String, dynamic>.from(response['data'] as Map),
    );
  }

  Future<Map<String, dynamic>> recoverCstStore([String path = '']) async {
    final res = await _callOneStringArg(
      'celestial_recover_cst_store',
      path,
      'Failed to recover .cst store from backup',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<List<String>> listCstBackups() async {
    final res = await _callZeroArg(
      'celestial_list_cst_backups',
      'Failed to list .cst backups',
    );
    return (res as List<dynamic>).map((e) => e.toString()).toList();
  }

  Future<Map<String, dynamic>> inspectStorageLayout() async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runZeroArgOffThread(
      dllPath,
      'celestial_inspect_storage_layout',
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to inspect storage layout');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<void> flushCst() async {
    if (!_isInitialized) return;
    try {
      await _callZeroArg('celestial_flush_cst', 'Failed to flush .cst store');
    } catch (_) {}
  }

  Future<int> cleanupTempFiles() async {
    if (!_isInitialized) await init();
    final res = await _callZeroArg(
      'celestial_cleanup_temp_files',
      'Failed to clean temporary files',
    );
    return ((res as Map?)?['removed_files'] as num?)?.toInt() ?? 0;
  }

  Future<Map<String, dynamic>> migrateStorageLayout({
    bool dryRun = true,
  }) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_migrate_storage_layout',
      jsonEncode({'dry_run': dryRun}),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Storage layout migration failed');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<Map<String, dynamic>> getSyncPerformanceConfig([
    String accountId = '',
  ]) async {
    final res = await _callOneStringArg(
      'celestial_get_sync_performance_config',
      accountId,
      'Failed to load sync performance settings',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> setSyncPerformanceConfig({
    String? accountId,
    Map<String, dynamic>? config,
  }) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_set_sync_performance_config',
      jsonEncode({'account_id': accountId, 'config': config}),
    );
    if (response['success'] != true) {
      throw Exception(
        response['error'] ?? 'Failed to save sync performance settings',
      );
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<Map<String, dynamic>> getCleanupPolicy() async {
    final res = await _callZeroArg(
      'celestial_get_cleanup_policy',
      'Failed to load cleanup policy',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> setCleanupPolicy(
    Map<String, dynamic> policy,
  ) async {
    if (!_isInitialized) await init();
    final response = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_set_cleanup_policy',
      jsonEncode(policy),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to save cleanup policy');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<Map<String, dynamic>> previewCleanupPolicy(
    Map<String, dynamic> policy,
  ) async {
    if (!_isInitialized) await init();
    final response = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_preview_cleanup_policy',
      jsonEncode(policy),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to preview cleanup policy');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<Map<String, dynamic>> runCleanupPolicy(
    Map<String, dynamic> policy,
  ) async {
    if (!_isInitialized) await init();
    final response = await _runNativeOffThread(
      _resolvedDllPath!,
      'celestial_run_cleanup_policy',
      jsonEncode(policy),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Email cleanup failed');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Future<DetailedConnectionTestResult> testConnectionDetailed({
    required String email,
    required String password,
    String incomingProtocol = 'imap',
    String authMode = 'password',
    required String imapHost,
    required int imapPort,
    bool imapSsl = true,
    required String smtpHost,
    required int smtpPort,
    bool smtpSsl = true,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'email': email.trim(),
      'password': password,
      'incoming_protocol': incomingProtocol,
      'auth_mode': authMode,
      'imap_host': imapHost.trim(),
      'imap_port': imapPort,
      'imap_ssl': imapSsl,
      'smtp_host': smtpHost.trim(),
      'smtp_port': smtpPort,
      'smtp_ssl': smtpSsl,
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_test_connection_detailed',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Connection test failed');
    }
    return DetailedConnectionTestResult.fromJson(
      Map<String, dynamic>.from(response['data'] as Map),
    );
  }

  Future<DetailedConnectionTestResult> testSavedAccountDetailed({
    required String accountId,
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'account_id': accountId,
      if (imapHost != null && imapHost.trim().isNotEmpty)
        'imap_host': imapHost.trim(),
      'imap_port': ?imapPort,
      'imap_ssl': ?imapSsl,
      if (smtpHost != null && smtpHost.trim().isNotEmpty)
        'smtp_host': smtpHost.trim(),
      'smtp_port': ?smtpPort,
      'smtp_ssl': ?smtpSsl,
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_test_saved_account_detailed',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(
        response['error'] ?? 'Saved credential connection test failed',
      );
    }
    return DetailedConnectionTestResult.fromJson(
      Map<String, dynamic>.from(response['data'] as Map),
    );
  }

  Future<String> testConnection({
    required String email,
    required String password,
    String incomingProtocol = 'imap',
    String authMode = 'password',
    required String imapHost,
    required int imapPort,
    bool imapSsl = true,
    required String smtpHost,
    required int smtpPort,
    bool smtpSsl = true,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'email': email.trim(),
      'password': password,
      'incoming_protocol': incomingProtocol,
      'auth_mode': authMode,
      'imap_host': imapHost.trim(),
      'imap_port': imapPort,
      'imap_ssl': imapSsl,
      'smtp_host': smtpHost.trim(),
      'smtp_port': smtpPort,
      'smtp_ssl': smtpSsl,
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_test_connection',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Connection test failed');
    }
    return response['data'] as String? ?? 'Connection verified successfully!';
  }

  Future<String> testSavedAccount({
    required String accountId,
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'account_id': accountId,
      if (imapHost != null && imapHost.trim().isNotEmpty)
        'imap_host': imapHost.trim(),
      'imap_port': ?imapPort,
      'imap_ssl': ?imapSsl,
      if (smtpHost != null && smtpHost.trim().isNotEmpty)
        'smtp_host': smtpHost.trim(),
      'smtp_port': ?smtpPort,
      'smtp_ssl': ?smtpSsl,
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_test_saved_account',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(
        response['error'] ?? 'Saved credential connection test failed',
      );
    }
    return response['data'] as String? ??
        'Saved credentials verified successfully!';
  }

  Future<AccountSyncResult> syncAccount(String accountId) async {
    if (!_isInitialized) await init();

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_sync_account',
      accountId,
    );

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Synchronization failed');
    }

    final data = response['data'];
    if (data is Map<String, dynamic>) {
      return AccountSyncResult.fromJson(data);
    }
    return AccountSyncResult(
      accountId: accountId,
      state: SyncConnectionState.upToDate,
      message: data?.toString() ?? 'Sync complete',
      timestamp: DateTime.now(),
    );
  }

  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(
    String accountId,
  ) async {
    if (!_isInitialized) await init();
    final getSyncDiagnostics = _getSyncDiagnosticsFn;
    if (getSyncDiagnostics == null) {
      throw Exception(
        'Synchronization diagnostics are unavailable because the native mail engine is outdated. Rebuild the Rust engine and restart the application.',
      );
    }
    final idPtr = accountId.toNativeUtf8();
    try {
      final response = _parseAndValidate(
        getSyncDiagnostics(idPtr),
        'Failed to load synchronization diagnostics',
      );
      final data = response['data'] as List<dynamic>? ?? const [];
      return data
          .map(
            (item) =>
                SyncDiagnosticRecord.fromJson(item as Map<String, dynamic>),
          )
          .toList();
    } finally {
      malloc.free(idPtr);
    }
  }

  SyncProgressSnapshot getSyncProgress() {
    if (!_isInitialized || _lib == null) {
      return const SyncProgressSnapshot();
    }
    final resPtr = _getSyncProgressFn();
    final response = _parseResponse(resPtr);
    if (response['success'] != true ||
        response['data'] is! Map<String, dynamic>) {
      return const SyncProgressSnapshot();
    }
    return SyncProgressSnapshot.fromJson(
      response['data'] as Map<String, dynamic>,
    );
  }

  Future<void> cancelSync([String? accountId]) async {
    if (!_isInitialized || _lib == null) return;
    final ptr = (accountId ?? '').toNativeUtf8();
    try {
      final resPtr = _cancelSyncFn(ptr);
      _parseResponse(resPtr);
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {
    if (!_isInitialized) await init();
    final resPtr = _setDownloadSpeedLimitFn(bytesPerSec < 0 ? 0 : bytesPerSec);
    final response = _parseResponse(resPtr);
    if (response['success'] != true) {
      throw Exception(
        response['error'] ?? 'Failed to set download speed limit',
      );
    }
  }

  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'download_url': downloadUrl.trim(),
      if (uploadUrl != null && uploadUrl.trim().isNotEmpty)
        'upload_url': uploadUrl.trim(),
      'upload_bytes': uploadBytes,
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_measure_network_speed',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Network speed measurement failed');
    }

    return InternetSpeedProbeResult.fromJson(
      response['data'] as Map<String, dynamic>,
    );
  }

  Future<EmailMessage> sendEmail({
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
    String? bodyHtml,
    List<EmailAttachment> attachments = const [],
    String? replyTo,
    DateTime? scheduledAt,
    String? identityName,
    String? identityEmail,
  }) async {
    if (!_isInitialized) await init();

    final attPayload = attachments
        .where((a) => a.localPath != null && a.localPath!.isNotEmpty)
        .map(
          (a) => {
            'filename': a.fileName,
            'content_type': a.mimeType,
            'local_path': a.localPath,
          },
        )
        .toList();

    final payload = jsonEncode({
      'account_id': accountId,
      'to': to,
      'cc': cc,
      'bcc': bcc,
      'subject': subject,
      'body_text': bodyText,
      'body_html': bodyHtml,
      'attachments': attPayload,
      if (replyTo != null && replyTo.trim().isNotEmpty) 'reply_to': replyTo.trim(),
      if (scheduledAt != null) 'scheduled_at': scheduledAt.millisecondsSinceEpoch,
      if (identityName != null && identityName.trim().isNotEmpty)
        'identity_name': identityName.trim(),
      if (identityEmail != null && identityEmail.trim().isNotEmpty)
        'identity_email': identityEmail.trim(),
    });

    final dllPath = _resolvedDllPath!;
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_send_email',
      payload,
    );

    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to send email');
    }

    final msgMap = response['data'] as Map<String, dynamic>;
    return _mapMessageRecord(msgMap);
  }

  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      'id': id,
      'account_id': accountId,
      'to': to,
      'cc': cc,
      'bcc': bcc,
      'subject': subject,
      'body_text': bodyText,
    });

    final ptr = payload.toNativeUtf8();
    try {
      final resPtr = _saveDraftFn(ptr);
      final response = _parseResponse(resPtr);
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to save draft');
      }
      return _mapMessageRecord(response['data'] as Map<String, dynamic>);
    } finally {
      malloc.free(ptr);
    }
  }

  Future<List<EmailFolder>> getFolders(String accountId) async {
    if (!_isInitialized) await init();

    final idPtr = accountId.toNativeUtf8();
    try {
      final resPtr = _getFoldersFn(idPtr);
      final response = _parseAndValidate(resPtr, 'Failed to load folders');

      final list = response['data'] as List<dynamic>? ?? [];
      return list.map((item) {
        final map = item as Map<String, dynamic>;
        final ftypeStr = (map['folder_type'] as String? ?? 'custom')
            .toLowerCase();
        FolderType ftype = FolderType.custom;
        if (ftypeStr == 'inbox') {
          ftype = FolderType.inbox;
        } else if (ftypeStr == 'sent') {
          ftype = FolderType.sent;
        } else if (ftypeStr == 'drafts') {
          ftype = FolderType.drafts;
        } else if (ftypeStr == 'archive') {
          ftype = FolderType.archive;
        } else if (ftypeStr == 'trash') {
          ftype = FolderType.trash;
        } else if (ftypeStr == 'spam') {
          ftype = FolderType.spam;
        }

        return EmailFolder(
          id: map['id'] as String,
          name: map['name'] as String,
          type: ftype,
          accountId: map['account_id'] as String? ?? accountId,
          parentId: map['parent_id'] as String?,
          isFavorite: map['is_favorite'] == true,
          isLocalOnly: map['is_local_only'] == true,
          sortOrder: map['sort_order'] as int? ?? 0,
          totalCount: map['total_count'] as int? ?? 0,
          unreadCount: map['unread_count'] as int? ?? 0,
        );
      }).toList();
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<MailboxCounts> getMailboxCounts() async {
    if (!_isInitialized) await init();

    final resPtr = _getMailboxCountsFn();
    final response = _parseAndValidate(resPtr, 'Failed to load mailbox counts');

    return MailboxCounts.fromJson(response['data'] as Map<String, dynamic>);
  }

  Future<List<EmailMessage>> getMessagesSummary(
    String folderId, {
    int limit = 200,
    int offset = 0,
  }) async {
    if (!_isInitialized) await init();

    final dllPath = _resolvedDllPath!;
    final response = await _runGetMessagesOffThread(
      dllPath,
      folderId,
      limit,
      offset,
      symbolName: 'celestial_get_messages_summary',
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to load message summaries');
    }

    final list = response['data'] as List<dynamic>? ?? [];
    return list
        .map((item) => _mapMessageRecord(item as Map<String, dynamic>))
        .toList();
  }

  Future<EmailMessage?> getMessageDetail(String messageId) async {
    if (!_isInitialized) await init();
    final res = await _callOneStringArg(
      'celestial_get_message_detail',
      messageId,
      'Failed to load message details',
    );
    if (res == null) return null;
    return _mapMessageRecord(Map<String, dynamic>.from(res as Map));
  }

  Future<List<EmailMessage>> getMessages(
    String folderId, {
    int limit = 200,
    int offset = 0,
  }) async {
    if (!_isInitialized) await init();

    final dllPath = _resolvedDllPath!;
    final response = await _runGetMessagesOffThread(
      dllPath,
      folderId,
      limit,
      offset,
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to load messages');
    }

    final list = response['data'] as List<dynamic>? ?? [];
    return list
        .map((item) => _mapMessageRecord(item as Map<String, dynamic>))
        .toList();
  }

  Future<List<EmailMessage>> searchMessages({
    String? sender,
    String? recipient,
    String? subject,
    String? body,
    String? accountId,
    String? tagId,
    bool? hasAttachments,
    bool? isRead,
    DateTime? dateFrom,
    DateTime? dateTo,
    String? quickQuery,
    bool useIndex = false,
    int limit = 500,
  }) async {
    if (!_isInitialized) await init();

    final payload = jsonEncode({
      if (sender != null && sender.isNotEmpty) 'sender': sender,
      if (recipient != null && recipient.isNotEmpty) 'recipient': recipient,
      if (subject != null && subject.isNotEmpty) 'subject': subject,
      if (body != null && body.isNotEmpty) 'body': body,
      if (accountId != null && accountId.isNotEmpty) 'account_id': accountId,
      if (tagId != null && tagId.isNotEmpty) 'tag_id': tagId,
      'has_attachments': ?hasAttachments,
      'is_read': ?isRead,
      if (dateFrom != null) 'date_from_ms': dateFrom.millisecondsSinceEpoch,
      if (dateTo != null) 'date_to_ms': dateTo.millisecondsSinceEpoch,
      if (quickQuery != null && quickQuery.isNotEmpty)
        'quick_query': quickQuery,
      'use_index': useIndex,
      'limit': limit,
    });

    final ptr = payload.toNativeUtf8();
    try {
      final resPtr = _searchMessagesFn(ptr);
      final response = _parseAndValidate(resPtr, 'Failed to search messages');
      final list = response['data'] as List<dynamic>? ?? [];
      return list
          .map((item) => _mapMessageRecord(item as Map<String, dynamic>))
          .toList();
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> markRead(String messageId, bool isRead) async {
    if (!_isInitialized) await init();
    final idPtr = messageId.toNativeUtf8();
    try {
      final resPtr = _markReadFn(idPtr, isRead ? 1 : 0);
      _parseAndValidate(resPtr, 'Failed to update read status');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<void> setStarred(String messageId, bool isStarred) async {
    if (!_isInitialized) await init();
    final idPtr = messageId.toNativeUtf8();
    try {
      final resPtr = _setStarredFn(idPtr, isStarred ? 1 : 0);
      _parseAndValidate(resPtr, 'Failed to update starred status');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<void> setImportant(String messageId, bool isImportant) async {
    if (!_isInitialized) await init();
    final idPtr = messageId.toNativeUtf8();
    try {
      final resPtr = _setImportantFn(idPtr, isImportant ? 1 : 0);
      _parseAndValidate(resPtr, 'Failed to update importance status');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<String> moveMessage(String messageId, String targetFolderId) async {
    if (!_isInitialized) await init();
    final idPtr = messageId.toNativeUtf8();
    final fldPtr = targetFolderId.toNativeUtf8();
    try {
      final resPtr = _moveMessageFn(idPtr, fldPtr);
      final response = _parseAndValidate(resPtr, 'Failed to move message');
      return response['data'] as String? ?? targetFolderId;
    } finally {
      malloc.free(idPtr);
      malloc.free(fldPtr);
    }
  }

  Future<String> copyMessage(String messageId, String targetFolderId) async {
    if (!_isInitialized) await init();
    final fn = _copyMessageFn;
    if (fn == null) throw StateError('Native copy_message symbol unavailable.');
    final idPtr = messageId.toNativeUtf8();
    final fldPtr = targetFolderId.toNativeUtf8();
    try {
      final resPtr = fn(idPtr, fldPtr);
      final response = _parseAndValidate(resPtr, 'Failed to copy message');
      return response['data'] as String? ?? '';
    } finally {
      malloc.free(idPtr);
      malloc.free(fldPtr);
    }
  }

  Future<int> moveMessagesBatch(
    List<String> messageIds,
    String targetFolderId,
  ) async {
    if (!_isInitialized) await init();
    final fn = _moveMessagesBatchFn;
    if (fn == null) {
      int count = 0;
      for (final id in messageIds) {
        await moveMessage(id, targetFolderId);
        count++;
      }
      return count;
    }
    final payloadPtr = jsonEncode({
      'message_ids': messageIds,
      'target_folder_id': targetFolderId,
    }).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      final response = _parseAndValidate(resPtr, 'Failed to move messages');
      return response['data'] as int? ?? 0;
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<int> copyMessagesBatch(
    List<String> messageIds,
    String targetFolderId,
  ) async {
    if (!_isInitialized) await init();
    final fn = _copyMessagesBatchFn;
    if (fn == null) {
      throw StateError('Native copy_messages_batch symbol unavailable.');
    }
    final payloadPtr = jsonEncode({
      'message_ids': messageIds,
      'target_folder_id': targetFolderId,
    }).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      final response = _parseAndValidate(resPtr, 'Failed to copy messages');
      return response['data'] as int? ?? 0;
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<EmailFolder> createFolder({
    required String accountId,
    required String name,
    String? parentId,
  }) async {
    if (!_isInitialized) await init();
    final fn = _createFolderFn;
    if (fn == null) {
      throw StateError('Native create_folder symbol unavailable.');
    }
    final payloadPtr = jsonEncode({
      'account_id': accountId,
      'name': name,
      if (parentId != null && parentId.isNotEmpty) 'parent_id': parentId,
    }).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      final response = _parseAndValidate(resPtr, 'Failed to create folder');
      final map = response['data'] as Map<String, dynamic>;
      return EmailFolder(
        id: map['id'] as String,
        name: map['name'] as String,
        type: FolderType.custom,
        accountId: map['account_id'] as String? ?? accountId,
        parentId: map['parent_id'] as String?,
        isFavorite: map['is_favorite'] == true,
        isLocalOnly: map['is_local_only'] == true,
        sortOrder: map['sort_order'] as int? ?? 0,
      );
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> renameFolder(String folderId, String newName) async {
    if (!_isInitialized) await init();
    final fn = _renameFolderFn;
    if (fn == null) {
      throw StateError('Native rename_folder symbol unavailable.');
    }
    final payloadPtr = jsonEncode({'folder_id': folderId, 'new_name': newName})
        .toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      _parseAndValidate(resPtr, 'Failed to rename folder');
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> deleteFolder(String folderId) async {
    if (!_isInitialized) await init();
    final fn = _deleteFolderFn;
    if (fn == null) {
      throw StateError('Native delete_folder symbol unavailable.');
    }
    final idPtr = folderId.toNativeUtf8();
    try {
      final resPtr = fn(idPtr);
      _parseAndValidate(resPtr, 'Failed to delete folder');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<void> moveFolder(String folderId, {String? newParentId}) async {
    if (!_isInitialized) await init();
    final fn = _moveFolderFn;
    if (fn == null) throw StateError('Native move_folder symbol unavailable.');
    final payloadPtr = jsonEncode({
      'folder_id': folderId,
      'new_parent_id': newParentId,
    }).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      _parseAndValidate(resPtr, 'Failed to move folder');
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> setFolderFavorite(String folderId, bool isFavorite) async {
    if (!_isInitialized) await init();
    final fn = _setFolderFavoriteFn;
    if (fn == null) {
      throw StateError('Native set_folder_favorite symbol unavailable.');
    }
    final idPtr = folderId.toNativeUtf8();
    try {
      final resPtr = fn(idPtr, isFavorite ? 1 : 0);
      _parseAndValidate(resPtr, 'Failed to update folder favorite');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<List<Map<String, dynamic>>> getMailRules() async {
    if (!_isInitialized) await init();
    final fn = _getRulesFn;
    if (fn == null) return const [];
    final resPtr = fn();
    final response = _parseAndValidate(resPtr, 'Failed to load mail rules');
    final list = response['data'] as List<dynamic>? ?? [];
    return list.cast<Map<String, dynamic>>();
  }

  Future<void> saveMailRule(Map<String, dynamic> ruleJson) async {
    if (!_isInitialized) await init();
    final fn = _saveRuleFn;
    if (fn == null) throw StateError('Native save_rule symbol unavailable.');
    final payloadPtr = jsonEncode(ruleJson).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      _parseAndValidate(resPtr, 'Failed to save mail rule');
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> deleteMailRule(String ruleId) async {
    if (!_isInitialized) await init();
    final fn = _deleteRuleFn;
    if (fn == null) throw StateError('Native delete_rule symbol unavailable.');
    final idPtr = ruleId.toNativeUtf8();
    try {
      final resPtr = fn(idPtr);
      _parseAndValidate(resPtr, 'Failed to delete mail rule');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<void> reorderMailRules(List<String> orderedIds) async {
    if (!_isInitialized) await init();
    final fn = _reorderRulesFn;
    if (fn == null) {
      throw StateError('Native reorder_rules symbol unavailable.');
    }
    final payloadPtr = jsonEncode(orderedIds).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      _parseAndValidate(resPtr, 'Failed to reorder mail rules');
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<Map<String, dynamic>> applyMailRules({
    required String scope, // 'selected' | 'folder' | 'all'
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) async {
    if (!_isInitialized) await init();
    final fn = _applyRulesFn;
    if (fn == null) throw StateError('Native apply_rules symbol unavailable.');
    final payloadPtr = jsonEncode({
      'scope': scope,
      'folder_id': ?folderId,
      'account_id': ?accountId,
      'message_ids': messageIds,
    }).toNativeUtf8();
    try {
      final resPtr = fn(payloadPtr);
      final response = _parseAndValidate(resPtr, 'Failed to apply mail rules');
      return response['data'] as Map<String, dynamic>? ?? {};
    } finally {
      malloc.free(payloadPtr);
    }
  }

  Future<void> deleteMessage(String messageId) async {
    if (!_isInitialized) await init();
    final idPtr = messageId.toNativeUtf8();
    try {
      final resPtr = _deleteMessageFn(idPtr);
      _parseAndValidate(resPtr, 'Failed to delete message');
    } finally {
      malloc.free(idPtr);
    }
  }

  Future<List<EmailTag>> getTags() async {
    if (!_isInitialized) await init();
    final resPtr = _getTagsFn();
    final response = _parseAndValidate(resPtr, 'Failed to load tags');
    final list = response['data'] as List<dynamic>? ?? [];
    return list.map((item) {
      final m = item as Map<String, dynamic>;
      Color color = const Color(0xFF3B82F6);
      try {
        final hex = (m['color'] as String? ?? '').replaceAll('#', '');
        if (hex.length == 6) color = Color(int.parse('0xFF$hex'));
      } catch (_) {}
      return EmailTag(
        id: m['id'] as String,
        name: m['name'] as String,
        color: color,
        isSystem: m['is_system'] as bool? ?? false,
      );
    }).toList();
  }

  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) async {
    if (!_isInitialized) await init();
    final hexColor =
        '#${(color.toARGB32() & 0xFFFFFF).toRadixString(16).padLeft(6, '0')}';
    final ptr = jsonEncode({'id': id, 'name': name, 'color': hexColor})
        .toNativeUtf8();
    try {
      final resPtr = _saveTagFn(ptr);
      final response = _parseResponse(resPtr);
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to save tag');
      }
      final m = response['data'] as Map<String, dynamic>;
      return EmailTag(
        id: m['id'] as String,
        name: m['name'] as String,
        color: color,
      );
    } finally {
      malloc.free(ptr);
    }
  }

  Future<bool> toggleMessageTag(String messageId, String tagId) async {
    if (!_isInitialized) await init();
    final midPtr = messageId.toNativeUtf8();
    final tidPtr = tagId.toNativeUtf8();
    try {
      final resPtr = _toggleMessageTagFn(midPtr, tidPtr);
      final response = _parseAndValidate(
        resPtr,
        'Failed to toggle message tag',
      );
      return response['data'] as bool? ?? false;
    } finally {
      malloc.free(midPtr);
      malloc.free(tidPtr);
    }
  }

  Future<EmailAccount> updateAccount({
    required String id,
    String? displayName,
    String? password,
    String? providerType,
    String? incomingProtocol,
    String? authMode,
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
    bool? isActive,
  }) async {
    if (!_isInitialized) await init();

    final payload = {
      'id': id,
      'display_name': ?displayName,
      'password': ?password,
      'provider_type': ?providerType,
      'incoming_protocol': ?incomingProtocol,
      'auth_mode': ?authMode,
      'imap_host': ?imapHost,
      'imap_port': ?imapPort,
      'imap_ssl': ?imapSsl,
      'smtp_host': ?smtpHost,
      'smtp_port': ?smtpPort,
      'smtp_ssl': ?smtpSsl,
      'is_active': ?isActive,
    };

    final ptr = jsonEncode(payload).toNativeUtf8();
    try {
      final resPtr = _updateAccountFn(ptr);
      final response = _parseResponse(resPtr);

      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to update account');
      }

      final data = response['data'] as Map<String, dynamic>;
      return _mapAccountRecord(data);
    } finally {
      malloc.free(ptr);
    }
  }

  Future<Map<String, String>> getSettings() async {
    if (!_isInitialized) await init();

    final resPtr = _getSettingsFn();
    final response = _parseAndValidate(resPtr, 'Failed to load settings');

    final data = response['data'] as Map<String, dynamic>? ?? {};
    return data.map((k, v) => MapEntry(k, v.toString()));
  }

  Future<void> setSetting(String key, String value) async {
    if (!_isInitialized) await init();

    final keyPtr = key.toNativeUtf8();
    final valPtr = value.toNativeUtf8();
    try {
      final resPtr = _setSettingFn(keyPtr, valPtr);
      _parseAndValidate(resPtr, 'Failed to save setting "$key"');
    } finally {
      malloc.free(keyPtr);
      malloc.free(valPtr);
    }
  }

  Future<String?> getOAuthClientSecret(String key) async {
    if (!_isInitialized) await init();

    final keyPtr = key.toNativeUtf8();
    try {
      final resPtr = _getOAuthClientSecretFn(keyPtr);
      final response = _parseAndValidate(
        resPtr,
        'Failed to load OAuth client secret',
      );
      final data = response['data'];
      return data is String && data.trim().isNotEmpty ? data : null;
    } finally {
      malloc.free(keyPtr);
    }
  }

  Future<void> setOAuthClientSecret(String key, String secret) async {
    if (!_isInitialized) await init();

    final keyPtr = key.toNativeUtf8();
    final secretPtr = secret.toNativeUtf8();
    try {
      final resPtr = _setOAuthClientSecretFn(keyPtr, secretPtr);
      _parseAndValidate(resPtr, 'Failed to save OAuth client secret');
    } finally {
      malloc.free(keyPtr);
      malloc.free(secretPtr);
    }
  }

  Future<List<Map<String, dynamic>>> getTasks() async {
    if (!_isInitialized) await init();
    final resPtr = _getTasksFn();
    final response = _parseAndValidate(resPtr, 'Failed to load tasks');
    final list = response['data'] as List<dynamic>? ?? [];
    return list.cast<Map<String, dynamic>>();
  }

  Future<Map<String, dynamic>> saveTask(Map<String, dynamic> task) async {
    if (!_isInitialized) await init();
    final ptr = jsonEncode(task).toNativeUtf8();
    try {
      final resPtr = _saveTaskFn(ptr);
      final response = _parseResponse(resPtr);
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to save task');
      }
      return response['data'] as Map<String, dynamic>;
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> deleteTask(String id) async {
    if (!_isInitialized) await init();
    final ptr = id.toNativeUtf8();
    try {
      final resPtr = _deleteTaskFn(ptr);
      _parseAndValidate(resPtr, 'Failed to delete task');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<List<ContactRecord>> getContacts() async {
    if (!_isInitialized) await init();
    final resPtr = _getContactsFn();
    final response = _parseAndValidate(resPtr, 'Failed to load contacts');
    final list = response['data'] as List<dynamic>? ?? const [];
    return list
        .cast<Map<String, dynamic>>()
        .map(ContactRecord.fromJson)
        .toList(growable: false);
  }

  Future<ContactRecord> saveContact(ContactRecord contact) async {
    if (!_isInitialized) await init();
    final ptr = jsonEncode(contact.toJson()).toNativeUtf8();
    try {
      final resPtr = _saveContactFn(ptr);
      final response = _parseAndValidate(resPtr, 'Failed to save contact');
      return ContactRecord.fromJson(
        Map<String, dynamic>.from(response['data'] as Map),
      );
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> deleteContact(String id) async {
    if (!_isInitialized) await init();
    final ptr = id.toNativeUtf8();
    try {
      final resPtr = _deleteContactFn(ptr);
      _parseAndValidate(resPtr, 'Failed to delete contact');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<List<Map<String, dynamic>>> getCalendars() async {
    if (!_isInitialized) await init();

    final resPtr = _getCalendarsFn();
    final response = _parseAndValidate(resPtr, 'Failed to load calendars');

    final list = response['data'] as List<dynamic>? ?? [];
    return list.cast<Map<String, dynamic>>();
  }

  Future<void> saveCalendar({
    required String id,
    String? accountId,
    required String name,
    required String color,
    bool isVisible = true,
  }) async {
    if (!_isInitialized) await init();

    final payload = {
      'id': id,
      'account_id': accountId,
      'name': name,
      'color': color,
      'is_visible': isVisible,
    };

    final ptr = jsonEncode(payload).toNativeUtf8();
    try {
      final resPtr = _saveCalendarFn(ptr);
      _parseAndValidate(resPtr, 'Failed to save calendar');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<List<CalendarEvent>> getEvents(DateTime start, DateTime end) async {
    if (!_isInitialized) await init();

    final resPtr = _getEventsFn(
      start.millisecondsSinceEpoch,
      end.millisecondsSinceEpoch,
    );
    final response = _parseAndValidate(
      resPtr,
      'Failed to load calendar events',
    );

    final list = response['data'] as List<dynamic>? ?? [];
    return list.map((item) {
      final map = item as Map<String, dynamic>;
      Color eventColor = const Color(0xFF38BDF8);
      try {
        final colorStr = (map['color'] as String? ?? '').replaceAll('#', '');
        if (colorStr.length == 6) {
          eventColor = Color(int.parse('0xFF$colorStr'));
        }
      } catch (_) {}

      return CalendarEvent(
        id: map['id'] as String,
        calendarId: map['calendar_id'] as String,
        title: map['title'] as String,
        description: map['description'] as String?,
        location: map['location'] as String?,
        startTime: DateTime.fromMillisecondsSinceEpoch(
          map['start_time'] as int,
        ),
        endTime: DateTime.fromMillisecondsSinceEpoch(map['end_time'] as int),
        isAllDay: map['is_all_day'] as bool? ?? false,
        color: eventColor,
      );
    }).toList();
  }

  Future<void> saveEvent(CalendarEvent event) async {
    if (!_isInitialized) await init();

    final hexColor =
        '#${(event.color.toARGB32() & 0xFFFFFF).toRadixString(16).padLeft(6, '0')}';
    final payload = {
      'id': event.id,
      'calendar_id': event.calendarId,
      'title': event.title,
      'description': event.description,
      'location': event.location,
      'start_time': event.startTime.millisecondsSinceEpoch,
      'end_time': event.endTime.millisecondsSinceEpoch,
      'is_all_day': event.isAllDay,
      'color': hexColor,
    };

    final ptr = jsonEncode(payload).toNativeUtf8();
    try {
      final resPtr = _saveEventFn(ptr);
      _parseAndValidate(resPtr, 'Failed to save calendar event');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> deleteEvent(String id) async {
    if (!_isInitialized) await init();

    final idPtr = id.toNativeUtf8();
    try {
      final resPtr = _deleteEventFn(idPtr);
      _parseAndValidate(resPtr, 'Failed to delete calendar event');
    } finally {
      malloc.free(idPtr);
    }
  }

  /// Fetches the full MIME body and attachments for a message on demand in a background isolate.
  Future<EmailMessage> fetchMessageBody(String messageId) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath;
    if (dllPath == null) {
      throw Exception('Native mail engine DLL is not loaded.');
    }

    final response = await Isolate.run(
      () => _invokeNativeInIsolate(
        dllPath,
        'celestial_fetch_message_body',
        messageId,
      ),
    );
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to fetch message body');
    }
    return _mapMessageRecord(response['data'] as Map<String, dynamic>);
  }

  /// Starts background IMAP IDLE watchers for active IMAP accounts.
  Future<void> startIdleWatchers() async {
    if (!_isInitialized) await init();
    final resPtr = _startIdleWatchersFn();
    _parseResponse(resPtr);
  }

  /// Returns account IDs that received IMAP IDLE new-mail notifications since the last poll.
  List<String> pollIdleUpdates() {
    if (!_isInitialized) return const [];
    final resPtr = _pollIdleUpdatesFn();
    final response = _parseResponse(resPtr);
    if (response['success'] != true) return const [];
    final list = response['data'] as List<dynamic>? ?? const [];
    return list.map((e) => e.toString()).toList();
  }

  Future<void> importFolder(Map<String, dynamic> folder) async {
    if (!_isInitialized) await init();
    final ptr = jsonEncode(folder).toNativeUtf8();
    try {
      final resPtr = _importFolderFn(ptr);
      _parseAndValidate(resPtr, 'Failed to import folder');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<String> createLocalArchiveAccount() async {
    if (!_isInitialized) await init();
    final resPtr = _createLocalArchiveFn();
    final response = _parseAndValidate(
      resPtr,
      'Failed to create the local mail archive',
    );
    final accountId = response['data']?.toString();
    if (accountId == null || accountId.isEmpty) {
      throw StateError('The mail engine returned no local archive account ID.');
    }
    return accountId;
  }

  Future<RawMimeImportResult> importRawMimeBatch(
    List<Map<String, dynamic>> messages,
  ) async {
    if (!_isInitialized) await init();
    if (messages.isEmpty) {
      return const RawMimeImportResult(
        inserted: 0,
        skipped: 0,
        failed: 0,
        errors: [],
      );
    }
    final dllPath = _resolvedDllPath;
    if (dllPath == null) {
      throw StateError('Native mail engine DLL is not loaded.');
    }
    final response = await _runNativeOffThread(
      dllPath,
      'celestial_import_raw_mime_batch',
      jsonEncode(messages),
    );
    if (response['success'] != true) {
      throw StateError(
        response['error']?.toString() ?? 'Failed to import MIME messages.',
      );
    }
    final data = response['data'] as Map<String, dynamic>? ?? const {};
    return RawMimeImportResult(
      inserted: (data['inserted'] as num?)?.toInt() ?? 0,
      skipped: (data['skipped'] as num?)?.toInt() ?? 0,
      failed: (data['failed'] as num?)?.toInt() ?? 0,
      errors: (data['errors'] as List<dynamic>? ?? const [])
          .map((error) => error.toString())
          .toList(),
    );
  }

  Future<int> importMessagesBatch(List<Map<String, dynamic>> messages) async {
    if (!_isInitialized) await init();
    if (messages.isEmpty) return 0;
    final ptr = jsonEncode(messages).toNativeUtf8();
    try {
      final resPtr = _importMessagesBatchFn(ptr);
      final response = _parseAndValidate(resPtr, 'Failed to import messages');
      return (response['data'] as num?)?.toInt() ?? 0;
    } finally {
      malloc.free(ptr);
    }
  }

  Future<int> importContactsBatch(List<Map<String, dynamic>> contacts) async {
    if (!_isInitialized) await init();
    if (contacts.isEmpty) return 0;
    final ptr = jsonEncode(contacts).toNativeUtf8();
    try {
      final resPtr = _importContactsBatchFn(ptr);
      final response = _parseAndValidate(resPtr, 'Failed to import contacts');
      return (response['data'] as num?)?.toInt() ?? 0;
    } finally {
      malloc.free(ptr);
    }
  }

  /// Resolves an up-to-date OAuth access token (refreshing if expired) or app password
  /// for the given account in a background isolate. Never logs the credential.
  Future<String> getAccountAccessCredential(String accountId) async {
    if (!_isInitialized) await init();
    final dllPath = _resolvedDllPath;
    if (dllPath == null) {
      throw Exception('Native mail engine DLL is not loaded.');
    }
    final response = await Isolate.run(
      () => _invokeNativeInIsolate(
        dllPath,
        'celestial_get_account_token',
        accountId,
      ),
    );
    if (response['success'] != true) {
      throw Exception(
        response['error'] ?? 'Failed to resolve account credential',
      );
    }
    return response['data'] as String;
  }

  // -------------------------------------------------------------------------
  // Serverless OTA Update Manager FFI
  // -------------------------------------------------------------------------

  bool get supportsOtaUpdates =>
      _isInitialized &&
      _getUpdateStatusFn != null &&
      _setUpdateChannelFn != null &&
      _checkForUpdatesFn != null;

  Map<String, dynamic>? getUpdateStatus() {
    final fn = _getUpdateStatusFn;
    if (!_isInitialized || fn == null) return null;
    final response = _parseAndValidate(fn(), 'Failed to get update status');
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to get update status');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Map<String, dynamic> setUpdateChannel(String channel) {
    final fn = _setUpdateChannelFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final ptr = channel.toNativeUtf8();
    try {
      final response =
          _parseAndValidate(fn(ptr), 'Failed to switch update channel');
      if (response['success'] != true) {
        throw Exception(response['error'] ?? 'Failed to switch update channel');
      }
      return Map<String, dynamic>.from(response['data'] as Map);
    } finally {
      malloc.free(ptr);
    }
  }

  Map<String, dynamic> setUpdateAutoCheck(bool enabled) {
    final fn = _setUpdateAutoCheckFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final ptr = (enabled ? 'true' : 'false').toNativeUtf8();
    try {
      final response =
          _parseAndValidate(fn(ptr), 'Failed to update auto-check setting');
      if (response['success'] != true) {
        throw Exception(
          response['error'] ?? 'Failed to update auto-check setting',
        );
      }
      return Map<String, dynamic>.from(response['data'] as Map);
    } finally {
      malloc.free(ptr);
    }
  }

  Map<String, dynamic> checkForUpdates() {
    final fn = _checkForUpdatesFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final response = _parseAndValidate(fn(), 'Failed to check for updates');
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to check for updates');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Map<String, dynamic> downloadUpdate() {
    final fn = _downloadUpdateFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final response = _parseAndValidate(fn(), 'Failed to download update');
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to download update');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Map<String, dynamic> cancelUpdateDownload() {
    final fn = _cancelUpdateDownloadFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final response =
        _parseAndValidate(fn(), 'Failed to cancel update download');
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to cancel update download');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Map<String, dynamic> deferUpdate() {
    final fn = _deferUpdateFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final response = _parseAndValidate(fn(), 'Failed to defer update');
    if (response['success'] != true) {
      throw Exception(response['error'] ?? 'Failed to defer update');
    }
    return Map<String, dynamic>.from(response['data'] as Map);
  }

  Map<String, dynamic> installUpdate({required bool restartAfter}) {
    final fn = _installUpdateFn;
    if (!_isInitialized || fn == null) {
      throw StateError('OTA updates unavailable in this native engine.');
    }
    final ptr = (restartAfter ? 'true' : 'false').toNativeUtf8();
    try {
      final response =
          _parseAndValidate(fn(ptr), 'Failed to install staged update');
      if (response['success'] != true) {
        throw Exception(
          response['error'] ?? 'Failed to install staged update',
        );
      }
      return Map<String, dynamic>.from(response['data'] as Map);
    } finally {
      malloc.free(ptr);
    }
  }

  Future<dynamic> _callZeroArg(String symbolName, String fallbackError) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<_CelestialGetAccountsC, _CelestialGetAccountsDart>(
      symbolName,
    );
    final resPtr = fn();
    final response = _parseAndValidate(resPtr, fallbackError);
    return response['data'];
  }

  Future<dynamic> _callOneStringArg(
    String symbolName,
    String arg,
    String fallbackError,
  ) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<_CelestialSyncAccountC, _CelestialSyncAccountDart>(
      symbolName,
    );
    final ptr = arg.toNativeUtf8();
    try {
      final resPtr = fn(ptr);
      final response = _parseAndValidate(resPtr, fallbackError);
      return response['data'];
    } finally {
      malloc.free(ptr);
    }
  }

  Future<dynamic> _callStringIntArg(
    String symbolName,
    String arg,
    int flag,
    String fallbackError,
  ) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<_CelestialMarkReadC, _CelestialMarkReadDart>(
      symbolName,
    );
    final ptr = arg.toNativeUtf8();
    try {
      final resPtr = fn(ptr, flag);
      final response = _parseAndValidate(resPtr, fallbackError);
      return response['data'];
    } finally {
      malloc.free(ptr);
    }
  }

  Future<dynamic> _callTwoStringsArg(
    String symbolName,
    String arg1,
    String arg2,
    String fallbackError,
  ) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<_CelestialMoveMessageC, _CelestialMoveMessageDart>(
      symbolName,
    );
    final ptr1 = arg1.toNativeUtf8();
    final ptr2 = arg2.toNativeUtf8();
    try {
      final resPtr = fn(ptr1, ptr2);
      final response = _parseAndValidate(resPtr, fallbackError);
      return response['data'];
    } finally {
      malloc.free(ptr1);
      malloc.free(ptr2);
    }
  }

  Future<Map<String, dynamic>> exportCstStore(String destinationPath) async {
    final res = await _callOneStringArg(
      'celestial_export_cst_store',
      destinationPath,
      'Failed to export .cst store',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> validateCstStore(String path) async {
    final res = await _callOneStringArg(
      'celestial_validate_cst_store',
      path,
      'Failed to validate .cst store',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> restoreCstStore(String path) async {
    final res = await _callOneStringArg(
      'celestial_restore_cst_store',
      path,
      'Failed to restore .cst store',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> migrateToCst([String destinationPath = '']) async {
    final res = await _callOneStringArg(
      'celestial_migrate_to_cst',
      destinationPath,
      'Failed to migrate storage to .cst',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> getStorageInfo() async {
    final res = await _callZeroArg(
      'celestial_get_storage_info',
      'Failed to load CST storage information',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> createCstStore(String path) async {
    final res = await _callOneStringArg(
      'celestial_create_cst_store',
      path,
      'Failed to create .cst storage container',
    );
    final info = Map<String, dynamic>.from(res as Map);
    final dir = info['storage_dir']?.toString();
    if (dir != null && dir.isNotEmpty) {
      _storageRoot = dir;
    }
    return info;
  }

  Future<Map<String, dynamic>> openCstStore(String path) async {
    final res = await _callOneStringArg(
      'celestial_open_cst_store',
      path,
      'Failed to open .cst storage container',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> backupCstStore([String destinationPath = '']) async {
    final res = await _callOneStringArg(
      'celestial_backup_cst_store',
      destinationPath,
      'Failed to create .cst backup',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> readCstAttachment(String attachmentId) async {
    final res = await _callOneStringArg(
      'celestial_read_cst_attachment',
      attachmentId,
      'Failed to read attachment from .cst store',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> getStorageDiagnostics() async {
    final res = await _callZeroArg(
      'celestial_get_storage_diagnostics',
      'Failed to get storage diagnostics',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> cleanupOrphanedFiles() async {
    final res = await _callZeroArg(
      'celestial_cleanup_orphaned_files',
      'Failed to cleanup orphaned files',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> setMessagePinned(String messageId, bool isPinned) async {
    await _callStringIntArg(
      'celestial_set_pinned',
      messageId,
      isPinned ? 1 : 0,
      'Failed to update pinned state',
    );
  }

  Future<void> setMessageSnoozed(String messageId, DateTime? until) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<
      Pointer<Utf8> Function(Pointer<Utf8>, Int64),
      Pointer<Utf8> Function(Pointer<Utf8>, int)
    >('celestial_set_snoozed');
    final ptr = messageId.toNativeUtf8();
    try {
      final resPtr = fn(ptr, until?.millisecondsSinceEpoch ?? 0);
      _parseAndValidate(resPtr, 'Failed to update snooze');
    } finally {
      malloc.free(ptr);
    }
  }

  Future<void> setMessageCategory(String messageId, String category) async {
    await _callTwoStringsArg(
      'celestial_set_category',
      messageId,
      category,
      'Failed to update category',
    );
  }

  Future<Map<String, dynamic>> analyzeMessageSecurity(String messageId) async {
    final res = await _callOneStringArg(
      'celestial_analyze_message_security',
      messageId,
      'Failed to analyze message security',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> getMessageHeaders(String messageId) async {
    final res = await _callOneStringArg(
      'celestial_get_message_headers',
      messageId,
      'Failed to fetch message headers',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<Map<String, dynamic>> getEncryptionStatus() async {
    final res = await _callZeroArg(
      'celestial_get_encryption_status',
      'Failed to load encryption status',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<List<Map<String, dynamic>>> getAccountIdentities(String accountId) async {
    final res = await _callOneStringArg(
      'celestial_get_account_identities',
      accountId,
      'Failed to get sending identities',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveAccountIdentity(Map<String, dynamic> identity) async {
    final res = await _callOneStringArg(
      'celestial_save_account_identity',
      jsonEncode(identity),
      'Failed to save sending identity',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteAccountIdentity(String id) async {
    await _callOneStringArg(
      'celestial_delete_account_identity',
      id,
      'Failed to delete sending identity',
    );
  }

  Future<List<Map<String, dynamic>>> getSavedSearches() async {
    final res = await _callZeroArg(
      'celestial_get_saved_searches',
      'Failed to load saved searches',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveSavedSearch(Map<String, dynamic> search) async {
    final res = await _callOneStringArg(
      'celestial_save_saved_search',
      jsonEncode(search),
      'Failed to save search',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteSavedSearch(String id) async {
    await _callOneStringArg(
      'celestial_delete_saved_search',
      id,
      'Failed to delete saved search',
    );
  }

  Future<Map<String, dynamic>> getSearchDiagnostics() async {
    final res = await _callZeroArg(
      'celestial_get_search_diagnostics',
      'Failed to load search diagnostics',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<int> rebuildSearchIndex() async {
    final res = await _callZeroArg(
      'celestial_rebuild_search_index',
      'Failed to rebuild search index',
    );
    return (res as num).toInt();
  }

  Future<Map<String, dynamic>> testRulePreview(Map<String, dynamic> ruleJson) async {
    final res = await _callOneStringArg(
      'celestial_test_rule_preview',
      jsonEncode(ruleJson),
      'Failed to preview rule',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<List<Map<String, dynamic>>> detectRuleConflicts() async {
    final res = await _callZeroArg(
      'celestial_detect_rule_conflicts',
      'Failed to detect rule conflicts',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<List<Map<String, dynamic>>> getRuleExecutionLogs({int limit = 100}) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<
      Pointer<Utf8> Function(Uint32),
      Pointer<Utf8> Function(int)
    >('celestial_get_rule_execution_logs');
    final resPtr = fn(limit);
    final res = _parseAndValidate(resPtr, 'Failed to get rule logs')['data'];
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<String> exportRulesJson() async {
    final res = await _callZeroArg(
      'celestial_export_rules',
      'Failed to export rules',
    );
    return const JsonEncoder.withIndent('  ').convert(res);
  }

  Future<int> importRulesJson(String jsonText) async {
    final res = await _callOneStringArg(
      'celestial_import_rules',
      jsonText,
      'Failed to import rules',
    );
    return (res as num).toInt();
  }

  Future<List<Map<String, dynamic>>> getWorkflows() async {
    final res = await _callZeroArg('celestial_get_workflows', 'Failed to load workflows');
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<List<Map<String, dynamic>>> getWorkflowTemplates() async {
    final res = await _callZeroArg(
      'celestial_get_workflow_templates',
      'Failed to load workflow templates',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveWorkflow(Map<String, dynamic> wf) async {
    final res = await _callOneStringArg(
      'celestial_save_workflow',
      jsonEncode(wf),
      'Failed to save workflow',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteWorkflow(String id) async {
    await _callOneStringArg('celestial_delete_workflow', id, 'Failed to delete workflow');
  }

  Future<Map<String, dynamic>> runWorkflow(String workflowId, String messageId) async {
    final res = await _callOneStringArg(
      'celestial_run_workflow',
      jsonEncode({'workflow_id': workflowId, 'message_id': messageId}),
      'Failed to run workflow',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<List<Map<String, dynamic>>> getWorkflowExecutions({int limit = 50}) async {
    if (!_isInitialized) await init();
    final lib = _lib;
    if (lib == null) throw StateError('Native mail engine DLL is not loaded.');
    final fn = lib.lookupFunction<
      Pointer<Utf8> Function(Uint32),
      Pointer<Utf8> Function(int)
    >('celestial_get_workflow_executions');
    final resPtr = fn(limit);
    final res = _parseAndValidate(resPtr, 'Failed to get workflow executions')['data'];
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> approveWorkflowExecution(String execId) async {
    final res = await _callOneStringArg(
      'celestial_approve_workflow_execution',
      execId,
      'Failed to approve workflow step',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<List<Map<String, dynamic>>> getEmailTemplates() async {
    final res = await _callZeroArg(
      'celestial_get_email_templates',
      'Failed to load templates',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveEmailTemplate(Map<String, dynamic> tpl) async {
    final res = await _callOneStringArg(
      'celestial_save_email_template',
      jsonEncode(tpl),
      'Failed to save template',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteEmailTemplate(String id) async {
    await _callOneStringArg(
      'celestial_delete_email_template',
      id,
      'Failed to delete template',
    );
  }

  Future<List<Map<String, dynamic>>> getEmailSignatures() async {
    final res = await _callZeroArg(
      'celestial_get_email_signatures',
      'Failed to load signatures',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveEmailSignature(Map<String, dynamic> sig) async {
    final res = await _callOneStringArg(
      'celestial_save_email_signature',
      jsonEncode(sig),
      'Failed to save signature',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteEmailSignature(String id) async {
    await _callOneStringArg(
      'celestial_delete_email_signature',
      id,
      'Failed to delete signature',
    );
  }

  Future<List<Map<String, dynamic>>> getContactGroups() async {
    final res = await _callZeroArg(
      'celestial_get_contact_groups',
      'Failed to load contact groups',
    );
    return (res as List<dynamic>)
        .map((e) => Map<String, dynamic>.from(e as Map))
        .toList();
  }

  Future<Map<String, dynamic>> saveContactGroup(Map<String, dynamic> grp) async {
    final res = await _callOneStringArg(
      'celestial_save_contact_group',
      jsonEncode(grp),
      'Failed to save contact group',
    );
    return Map<String, dynamic>.from(res as Map);
  }

  Future<void> deleteContactGroup(String id) async {
    await _callOneStringArg(
      'celestial_delete_contact_group',
      id,
      'Failed to delete contact group',
    );
  }

  Future<int> extractContactsFromMail() async {
    final res = await _callZeroArg(
      'celestial_extract_contacts_from_mail',
      'Failed to extract contacts',
    );
    return (res as num).toInt();
  }

  Future<String> redactDiagnosticText(String text) async {
    final res = await _callOneStringArg(
      'celestial_redact_diagnostic_text',
      text,
      'Failed to redact diagnostics',
    );
    return res as String;
  }

  Map<String, dynamic> _parseAndValidate(
    Pointer<Utf8> resPtr,
    String fallbackError,
  ) {
    final response = _parseResponse(resPtr);
    if (response['success'] != true) {
      throw Exception(response['error'] ?? fallbackError);
    }
    return response;
  }

  Map<String, dynamic> _parseResponse(Pointer<Utf8> resPtr) {
    if (resPtr == nullptr) {
      return {'success': false, 'error': 'Null native pointer returned'};
    }
    try {
      final str = resPtr.toDartString();
      return jsonDecode(str) as Map<String, dynamic>;
    } finally {
      _freeStringFn(resPtr);
    }
  }

  EmailMessage _mapMessageRecord(Map<String, dynamic> map) {
    final toList =
        (map['to_recipients'] as List<dynamic>?)
            ?.map((e) => e.toString())
            .toList() ??
        [];
    final ccList =
        (map['cc_recipients'] as List<dynamic>?)
            ?.map((e) => e.toString())
            .toList() ??
        [];
    final bccList =
        (map['bcc_recipients'] as List<dynamic>?)
            ?.map((e) => e.toString())
            .toList() ??
        [];
    final tagIds =
        (map['tag_ids'] as List<dynamic>?)?.map((e) => e.toString()).toList() ??
        [];
    final rawAtts = map['attachments'] as List<dynamic>? ?? [];
    final inlineCidEntries = map['inline_cids'] as List<dynamic>? ?? [];
    final Map<String, String> inlineCidsMap = {};
    for (final entry in inlineCidEntries) {
      if (entry is Map) {
        final cid = entry['content_id']?.toString() ?? '';
        final lp = entry['local_path']?.toString() ?? '';
        if (cid.isNotEmpty && lp.isNotEmpty) {
          inlineCidsMap[cid] = lp;
        }
      }
    }

    final attachments = rawAtts.map((item) {
      final a = item as Map<String, dynamic>;
      final fname = a['filename'] as String? ?? 'attachment';
      final lp = a['local_path'] as String?;
      final isCid = fname.startsWith('cid_');
      if (isCid && lp != null && lp.isNotEmpty) {
        inlineCidsMap.putIfAbsent(fname.substring(4), () => lp);
      }
      return EmailAttachment(
        id: a['id'] as String? ?? '',
        fileName: fname,
        fileSizeBytes: a['size_bytes'] as int? ?? 0,
        mimeType: a['content_type'] as String? ?? 'application/octet-stream',
        localPath: lp,
        isInline: isCid,
        isDownloaded: a['is_downloaded'] as bool? ?? (lp != null && lp.isNotEmpty),
      );
    }).toList();

    final timestampMillis =
        map['timestamp'] as int? ?? DateTime.now().millisecondsSinceEpoch;
    final snoozedMs = map['snoozed_until'] as int?;

    return EmailMessage(
      id: map['id'] as String,
      accountId: map['account_id'] as String,
      folderId: map['folder_id'] as String,
      senderName: map['sender_name'] as String? ?? '',
      senderAddress: map['sender_address'] as String? ?? '',
      toRecipients: toList,
      ccRecipients: ccList,
      bccRecipients: bccList,
      subject: map['subject'] as String? ?? '(No subject)',
      snippet: map['snippet'] as String? ?? '',
      bodyText: map['body_text'] as String? ?? '',
      bodyHtml: map['body_html'] as String?,
      timestamp: DateTime.fromMillisecondsSinceEpoch(timestampMillis),
      isRead: map['is_read'] as bool? ?? false,
      isStarred: map['is_starred'] as bool? ?? false,
      isImportant: map['is_important'] as bool? ?? false,
      isDraft: map['is_draft'] as bool? ?? false,
      hasExternalImages:
          (map['body_html'] as String?)?.contains('http') ?? false,
      tagIds: tagIds,
      attachments: attachments,
      category: map['category'] as String? ?? 'primary',
      categoryOverridden: map['category_overridden'] as bool? ?? false,
      isPinned: map['is_pinned'] as bool? ?? false,
      snoozedUntil: snoozedMs != null && snoozedMs > 0
          ? DateTime.fromMillisecondsSinceEpoch(snoozedMs)
          : null,
      threadId: map['thread_id'] as String?,
      listId: map['list_id'] as String?,
      spamStatus: map['spam_status'] as String? ?? 'clean',
      inlineCids: inlineCidsMap,
    );
  }

  EmailAccount _mapAccountRecord(Map<String, dynamic> map) {
    final provStr = (map['provider_type'] as String? ?? 'custom').toLowerCase();
    final proto = (map['incoming_protocol'] as String? ?? 'imap').toLowerCase();
    ProviderType provType = ProviderType.genericImap;
    if (provStr == 'local_archive') {
      provType = ProviderType.localArchive;
    } else if (provStr.contains('gmail') || provStr.contains('google')) {
      provType = ProviderType.gmail;
    } else if (provStr.contains('365')) {
      provType = ProviderType.microsoft365;
    } else if (provStr.contains('outlook') || provStr.contains('hotmail')) {
      provType = ProviderType.outlook;
    } else if (provStr.contains('icloud')) {
      provType = ProviderType.icloud;
    } else if (provStr.contains('yahoo')) {
      provType = ProviderType.yahoo;
    } else if (provStr.contains('pop') || proto == 'pop3') {
      provType = ProviderType.genericPop3;
    }

    final lastSyncMs = map['last_sync_time'] as int? ?? 0;
    final syncStatusRaw = map['sync_status'] as String? ?? 'not_connected';
    final authModeStr = (map['auth_mode'] as String? ?? 'password')
        .toLowerCase();
    final AuthMode authMode;
    if (authModeStr == 'local') {
      authMode = AuthMode.localArchive;
    } else if (authModeStr == 'oauth2') {
      authMode = AuthMode.oauth2;
    } else if (authModeStr == 'app_password') {
      authMode = AuthMode.appPassword;
    } else {
      authMode = AuthMode.plainPassword;
    }

    return EmailAccount(
      id: map['id'] as String,
      displayName: map['display_name'] as String,
      emailAddress: map['email'] as String,
      providerType: provType,
      authMode: authMode,
      incomingProtocol: proto,
      incomingUsername: map['incoming_username'] as String? ?? (map['email'] as String? ?? ''),
      incomingSecurity: map['incoming_security'] as String? ?? ((map['imap_ssl'] as bool? ?? true) ? 'ssl_tls' : 'starttls'),
      imapHost: map['imap_host'] as String? ?? '',
      imapPort: map['imap_port'] as int? ?? (proto == 'pop3' ? 995 : 993),
      imapSsl: map['imap_ssl'] as bool? ?? true,
      smtpHost: map['smtp_host'] as String? ?? '',
      smtpPort: map['smtp_port'] as int? ?? 465,
      smtpSsl: map['smtp_ssl'] as bool? ?? true,
      smtpUsername: map['smtp_username'] as String? ?? (map['incoming_username'] as String? ?? (map['email'] as String? ?? '')),
      smtpSecurity: map['smtp_security'] as String? ?? ((map['smtp_ssl'] as bool? ?? true) ? 'ssl_tls' : 'starttls'),
      smtpAuthMode: map['smtp_auth_mode'] as String? ?? authModeStr,
      leaveOnServer: map['leave_on_server'] as bool? ?? true,
      isActive: map['is_active'] as bool? ?? true,
      autoSyncEnabled: map['auto_sync_enabled'] as bool? ?? true,
      isDefault: false,
      hasCredentials: map['has_credentials'] as bool? ?? false,
      syncState: SyncConnectionStateX.fromBackend(syncStatusRaw),
      lastSyncTime: lastSyncMs > 0
          ? DateTime.fromMillisecondsSinceEpoch(lastSyncMs)
          : null,
      lastError: map['last_error'] as String?,
      unreadCount: map['unread_count'] as int? ?? 0,
      totalCount: map['total_count'] as int? ?? 0,
    );
  }
}
