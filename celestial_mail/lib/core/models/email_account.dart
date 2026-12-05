import 'email_folder.dart';
import 'sync_status.dart';

enum ProviderType {
  gmail,
  outlook,
  microsoft365,
  yahoo,
  icloud,
  localArchive,
  genericImap,
  genericPop3,
}

enum AuthMode { oauth2, appPassword, plainPassword, localArchive }

class EmailAccount {
  final String id;
  final String displayName;
  final String emailAddress;
  final ProviderType providerType;
  final AuthMode authMode;
  final String incomingProtocol;
  final String imapHost;
  final int imapPort;
  final bool imapSsl;
  final String smtpHost;
  final int smtpPort;
  final bool smtpSsl;
  final bool isActive;
  final bool autoSyncEnabled;
  final bool isDefault;
  final bool hasCredentials;
  final SyncConnectionState syncState;
  final DateTime? lastSyncTime;
  final String? lastError;
  final int unreadCount;
  final int totalCount;
  final List<EmailFolder> folders;

  const EmailAccount({
    required this.id,
    required this.displayName,
    required this.emailAddress,
    required this.providerType,
    required this.authMode,
    this.incomingProtocol = 'imap',
    this.imapHost = '',
    this.imapPort = 993,
    this.imapSsl = true,
    this.smtpHost = '',
    this.smtpPort = 465,
    this.smtpSsl = true,
    this.isActive = true,
    this.autoSyncEnabled = true,
    this.isDefault = false,
    this.hasCredentials = false,
    this.syncState = SyncConnectionState.notConnected,
    this.lastSyncTime,
    this.lastError,
    this.unreadCount = 0,
    this.totalCount = 0,
    this.folders = const [],
  });

  static const none = EmailAccount(
    id: '',
    displayName: 'No Account',
    emailAddress: '',
    providerType: ProviderType.genericImap,
    authMode: AuthMode.plainPassword,
  );

  bool get isValid => id.isNotEmpty;

  bool get isGoogleAccount {
    final normalizedEmail = emailAddress.trim().toLowerCase();
    return providerType == ProviderType.gmail ||
        normalizedEmail.endsWith('@gmail.com') ||
        normalizedEmail.endsWith('@googlemail.com');
  }

  bool get isGoogleMailIntegrationDisabled {
    return isGoogleAccount && authMode == AuthMode.oauth2;
  }

  String get providerLabel {
    switch (providerType) {
      case ProviderType.localArchive:
        return 'Local mail archive';
      case ProviderType.gmail:
        return authMode == AuthMode.oauth2
            ? 'Google / Gmail (OAuth disabled)'
            : 'Gmail';
      case ProviderType.microsoft365:
        return 'Microsoft 365';
      case ProviderType.outlook:
        return 'Outlook';
      case ProviderType.icloud:
        return 'Apple iCloud';
      case ProviderType.yahoo:
        return 'Yahoo Mail';
      case ProviderType.genericPop3:
        return 'POP3';
      case ProviderType.genericImap:
        return incomingProtocol.toLowerCase() == 'pop3' ? 'POP3' : 'IMAP';
    }
  }

  String get connectionBadgeLabel {
    if (isGoogleMailIntegrationDisabled) return 'Google integration disabled';
    if (providerType == ProviderType.localArchive) {
      return 'Local Archive';
    }
    if (incomingProtocol.toLowerCase() == 'pop3' ||
        providerType == ProviderType.genericPop3) {
      return providerType == ProviderType.gmail ? 'Gmail POP3' : 'POP3';
    }
    switch (providerType) {
      case ProviderType.gmail:
        return authMode == AuthMode.oauth2 ? 'Google OAuth' : 'Gmail IMAP';
      case ProviderType.microsoft365:
        return 'Microsoft 365';
      case ProviderType.outlook:
        return authMode == AuthMode.oauth2 ? 'Outlook OAuth' : 'Outlook';
      case ProviderType.icloud:
        return 'Apple iCloud';
      case ProviderType.yahoo:
        return 'Yahoo Mail';
      case ProviderType.genericPop3:
        return 'POP3';
      case ProviderType.genericImap:
        return 'IMAP';
      case ProviderType.localArchive:
        return 'Local Archive';
    }
  }

  String get connectionMethod {
    if (isGoogleMailIntegrationDisabled) return 'Temporarily disabled';
    if (providerType == ProviderType.localArchive) {
      return 'Stored on this device · No network connection';
    }
    if (authMode == AuthMode.oauth2) {
      switch (providerType) {
        case ProviderType.gmail:
          return 'Temporarily disabled';
        case ProviderType.microsoft365:
          return '${incomingProtocol.toUpperCase()} · Microsoft 365 OAuth 2.0';
        case ProviderType.outlook:
          return '${incomingProtocol.toUpperCase()} · Outlook.com OAuth 2.0';
        default:
          return '${incomingProtocol.toUpperCase()} · OAuth 2.0';
      }
    }
    final authLabel = authMode == AuthMode.appPassword
        ? 'App Password'
        : 'Password';
    return '${incomingProtocol.toUpperCase()} · $authLabel';
  }

  String get initials {
    if (!isValid) return '+';
    final trimmed = displayName.trim();
    if (trimmed.isEmpty) {
      return emailAddress.isNotEmpty ? emailAddress[0].toUpperCase() : 'M';
    }
    final parts = trimmed
        .split(RegExp(r'\s+'))
        .where((p) => p.isNotEmpty)
        .toList();
    if (parts.length > 1) {
      return (parts[0][0] + parts[1][0]).toUpperCase();
    }
    return trimmed.substring(0, trimmed.length.clamp(1, 2)).toUpperCase();
  }

  EmailAccount copyWith({
    String? displayName,
    String? emailAddress,
    ProviderType? providerType,
    AuthMode? authMode,
    String? incomingProtocol,
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
    bool? isActive,
    bool? autoSyncEnabled,
    bool? isDefault,
    bool? hasCredentials,
    SyncConnectionState? syncState,
    DateTime? Function()? lastSyncTime,
    String? Function()? lastError,
    int? unreadCount,
    int? totalCount,
    List<EmailFolder>? folders,
  }) {
    return EmailAccount(
      id: id,
      displayName: displayName ?? this.displayName,
      emailAddress: emailAddress ?? this.emailAddress,
      providerType: providerType ?? this.providerType,
      authMode: authMode ?? this.authMode,
      incomingProtocol: incomingProtocol ?? this.incomingProtocol,
      imapHost: imapHost ?? this.imapHost,
      imapPort: imapPort ?? this.imapPort,
      imapSsl: imapSsl ?? this.imapSsl,
      smtpHost: smtpHost ?? this.smtpHost,
      smtpPort: smtpPort ?? this.smtpPort,
      smtpSsl: smtpSsl ?? this.smtpSsl,
      isActive: isActive ?? this.isActive,
      autoSyncEnabled: autoSyncEnabled ?? this.autoSyncEnabled,
      isDefault: isDefault ?? this.isDefault,
      hasCredentials: hasCredentials ?? this.hasCredentials,
      syncState: syncState ?? this.syncState,
      lastSyncTime: lastSyncTime != null ? lastSyncTime() : this.lastSyncTime,
      lastError: lastError != null ? lastError() : this.lastError,
      unreadCount: unreadCount ?? this.unreadCount,
      totalCount: totalCount ?? this.totalCount,
      folders: folders ?? this.folders,
    );
  }
}
