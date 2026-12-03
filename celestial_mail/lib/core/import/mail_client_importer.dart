class ImportCancellationToken {
  bool _isCancelled = false;
  bool get isCancelled => _isCancelled;
  void cancel() => _isCancelled = true;
}

class ImportPreview {
  final String clientName;
  final String sourcePath;
  final int accountCount;
  final int folderCount;
  final int messageCount;
  final int contactCount;
  final int calendarEventCount;
  final List<String> warnings;
  final bool settingsAvailable;
  final List<String> unsupportedFormats;

  const ImportPreview({
    required this.clientName,
    required this.sourcePath,
    this.accountCount = 0,
    this.folderCount = 0,
    this.messageCount = 0,
    this.contactCount = 0,
    this.calendarEventCount = 0,
    this.warnings = const [],
    this.settingsAvailable = false,
    this.unsupportedFormats = const [],
  });

  int get totalItems =>
      accountCount + folderCount + messageCount + contactCount + calendarEventCount;
}

class ImportSelection {
  final bool importAccounts;
  final bool importFoldersAndMail;
  final bool importContacts;
  final bool importCalendars;
  final bool importSettings;

  const ImportSelection({
    this.importAccounts = true,
    this.importFoldersAndMail = true,
    this.importContacts = true,
    this.importCalendars = true,
    this.importSettings = false,
  });
}

class ImportProgress {
  final String stage;
  final int processed;
  final int total;

  const ImportProgress({
    required this.stage,
    required this.processed,
    required this.total,
  });

  double? get fraction => total > 0 ? (processed / total).clamp(0.0, 1.0) : null;
}

class ImportSummary {
  final int accountsImported;
  final int foldersImported;
  final int messagesImported;
  final int messagesSkipped;
  final int messagesFailed;
  final int contactsImported;
  final int eventsImported;
  final int settingsImported;
  final bool cancelled;
  final List<String> errors;

  const ImportSummary({
    this.accountsImported = 0,
    this.foldersImported = 0,
    this.messagesImported = 0,
    this.messagesSkipped = 0,
    this.messagesFailed = 0,
    this.contactsImported = 0,
    this.eventsImported = 0,
    this.settingsImported = 0,
    this.cancelled = false,
    this.errors = const [],
  });
}

/// Abstract importer interface so eM Client, Thunderbird, Outlook PST/OST, etc.
/// can be plugged in behind a uniform contract.
abstract class MailClientImporter {
  String get id;
  String get clientName;
  String get description;

  /// Auto-detects candidate profile/data directories on the current OS.
  Future<List<String>> detectDataPaths();

  /// Scans [sourcePath] strictly read-only and returns item counts for preview.
  Future<ImportPreview> scanPreview(String sourcePath);

  /// Runs the import off the UI isolate, reporting progress and honoring [cancelToken].
  Future<ImportSummary> runImport({
    required String sourcePath,
    required ImportSelection selection,
    required void Function(ImportProgress progress) onProgress,
    required ImportCancellationToken cancelToken,
  });
}
