import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../models/email_account.dart';
import '../models/email_folder.dart';
import '../models/email_message.dart';
import '../models/email_tag.dart';
import '../models/sync_status.dart';
import '../rust/native_mail_service.dart';

/// Repository layer mediating between Riverpod state and the SQLite / Rust mail engine.
abstract class MailRepository {
  Future<void> initialize();
  Future<List<EmailAccount>> getAccounts();
  Future<EmailAccount> addAccount({
    required String email,
    required String displayName,
    required String password,
    required ProviderType providerType,
    required String incomingProtocol,
    String authMode = 'password',
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  });
  Future<void> removeAccount(String accountId);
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
  });
  Future<List<EmailFolder>> getAccountFolders(String accountId);
  Future<MailboxCounts> getMailboxCounts();
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  });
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
  });
  Future<AccountSyncResult> syncAccount(String accountId);
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(String accountId) =>
      throw UnimplementedError('getSyncDiagnostics not implemented');
  SyncProgressSnapshot getSyncProgress();
  Future<EmailMessage> fetchMessageBody(String messageId) =>
      throw UnimplementedError('fetchMessageBody not implemented');
  Future<void> startIdleWatchers() async {}
  List<String> pollIdleUpdates() => const [];
  Future<void> cancelSync([String? accountId]);
  Future<void> setDownloadSpeedLimit(int bytesPerSec);
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  });
  Future<EmailMessage> sendEmail({
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
    String? bodyHtml,
    List<EmailAttachment> attachments = const [],
  });
  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  });
  Future<void> markRead(String messageId, bool isRead);
  Future<void> setStarred(String messageId, bool isStarred);
  Future<void> setImportant(String messageId, bool isImportant);
  Future<String> moveMessage(String messageId, String targetFolderId);
  Future<void> deleteMessage(String messageId);
  Future<List<EmailTag>> getTags();
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  });
  Future<bool> toggleMessageTag(String messageId, String tagId);
  Future<Map<String, String>> getSettings();
  Future<void> setSetting(String key, String value);
  Future<String?> getOAuthClientSecret(String key) async => null;
  Future<List<Map<String, dynamic>>> getMailRules() =>
      throw UnimplementedError('getMailRules not implemented');
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) =>
      throw UnimplementedError('saveMailRule not implemented');
  Future<void> deleteMailRule(String ruleId) =>
      throw UnimplementedError('deleteMailRule not implemented');
  Future<void> reorderMailRules(List<String> orderedIds) =>
      throw UnimplementedError('reorderMailRules not implemented');
  Future<Map<String, dynamic>> applyMailRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) => throw UnimplementedError('applyMailRules not implemented');
  Future<String?> pickLocalFile();
}

class NativeMailRepository implements MailRepository {
  final NativeMailService _service;

  NativeMailRepository([NativeMailService? service])
    : _service = service ?? NativeMailService.instance;

  @override
  Future<void> initialize() => _service.init();

  @override
  Future<List<EmailAccount>> getAccounts() => _service.getAccounts();

  @override
  Future<EmailAccount> addAccount({
    required String email,
    required String displayName,
    required String password,
    required ProviderType providerType,
    required String incomingProtocol,
    String authMode = 'password',
    String? imapHost,
    int? imapPort,
    bool? imapSsl,
    String? smtpHost,
    int? smtpPort,
    bool? smtpSsl,
  }) {
    return _service.addAccount(
      email: email,
      displayName: displayName,
      password: password,
      providerType: providerType.name,
      incomingProtocol: incomingProtocol,
      authMode: authMode,
      imapHost: imapHost,
      imapPort: imapPort,
      imapSsl: imapSsl,
      smtpHost: smtpHost,
      smtpPort: smtpPort,
      smtpSsl: smtpSsl,
    );
  }

  @override
  Future<void> removeAccount(String accountId) =>
      _service.removeAccount(accountId);

  @override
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
  }) {
    return _service.updateAccount(
      id: id,
      displayName: displayName,
      password: password,
      providerType: providerType,
      incomingProtocol: incomingProtocol,
      authMode: authMode,
      imapHost: imapHost,
      imapPort: imapPort,
      imapSsl: imapSsl,
      smtpHost: smtpHost,
      smtpPort: smtpPort,
      smtpSsl: smtpSsl,
      isActive: isActive,
    );
  }

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) =>
      _service.getFolders(accountId);

  @override
  Future<MailboxCounts> getMailboxCounts() => _service.getMailboxCounts();

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) => _service.getMessages(filterId, limit: limit, offset: offset);

  @override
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
  }) {
    return _service.searchMessages(
      sender: sender,
      recipient: recipient,
      subject: subject,
      body: body,
      accountId: accountId,
      tagId: tagId,
      hasAttachments: hasAttachments,
      isRead: isRead,
      dateFrom: dateFrom,
      dateTo: dateTo,
      quickQuery: quickQuery,
      useIndex: useIndex,
    );
  }

  @override
  Future<AccountSyncResult> syncAccount(String accountId) =>
      _service.syncAccount(accountId);

  @override
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(String accountId) =>
      _service.getSyncDiagnostics(accountId);

  @override
  SyncProgressSnapshot getSyncProgress() => _service.getSyncProgress();

  @override
  Future<EmailMessage> fetchMessageBody(String messageId) =>
      _service.fetchMessageBody(messageId);

  @override
  Future<void> startIdleWatchers() => _service.startIdleWatchers();

  @override
  List<String> pollIdleUpdates() => _service.pollIdleUpdates();

  @override
  Future<void> cancelSync([String? accountId]) =>
      _service.cancelSync(accountId);

  @override
  Future<void> setDownloadSpeedLimit(int bytesPerSec) =>
      _service.setDownloadSpeedLimit(bytesPerSec);

  @override
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) => _service.measureNetworkSpeed(
    downloadUrl: downloadUrl,
    uploadUrl: uploadUrl,
    uploadBytes: uploadBytes,
  );

  @override
  Future<EmailMessage> sendEmail({
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
    String? bodyHtml,
    List<EmailAttachment> attachments = const [],
  }) {
    return _service.sendEmail(
      accountId: accountId,
      to: to,
      cc: cc,
      bcc: bcc,
      subject: subject,
      bodyText: bodyText,
      bodyHtml: bodyHtml,
      attachments: attachments,
    );
  }

  @override
  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) {
    return _service.saveDraft(
      id: id,
      accountId: accountId,
      to: to,
      cc: cc,
      bcc: bcc,
      subject: subject,
      bodyText: bodyText,
    );
  }

  @override
  Future<void> markRead(String messageId, bool isRead) =>
      _service.markRead(messageId, isRead);

  @override
  Future<void> setStarred(String messageId, bool isStarred) =>
      _service.setStarred(messageId, isStarred);

  @override
  Future<void> setImportant(String messageId, bool isImportant) =>
      _service.setImportant(messageId, isImportant);

  @override
  Future<String> moveMessage(String messageId, String targetFolderId) =>
      _service.moveMessage(messageId, targetFolderId);

  @override
  Future<void> deleteMessage(String messageId) =>
      _service.deleteMessage(messageId);

  @override
  Future<List<EmailTag>> getTags() => _service.getTags();

  @override
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) => _service.saveTag(id: id, name: name, color: color);

  @override
  Future<bool> toggleMessageTag(String messageId, String tagId) =>
      _service.toggleMessageTag(messageId, tagId);

  @override
  Future<Map<String, String>> getSettings() => _service.getSettings();

  @override
  Future<void> setSetting(String key, String value) =>
      _service.setSetting(key, value);

  @override
  Future<String?> getOAuthClientSecret(String key) =>
      _service.getOAuthClientSecret(key);

  @override
  Future<List<Map<String, dynamic>>> getMailRules() => _service.getMailRules();

  @override
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) =>
      _service.saveMailRule(ruleJson);

  @override
  Future<void> deleteMailRule(String ruleId) => _service.deleteMailRule(ruleId);

  @override
  Future<void> reorderMailRules(List<String> orderedIds) =>
      _service.reorderMailRules(orderedIds);

  @override
  Future<Map<String, dynamic>> applyMailRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) => _service.applyMailRules(
    scope: scope,
    folderId: folderId,
    accountId: accountId,
    messageIds: messageIds,
  );

  @override
  Future<String?> pickLocalFile() => _service.pickLocalFile();
}

final mailRepositoryProvider = Provider<MailRepository>((ref) {
  return NativeMailRepository();
});
