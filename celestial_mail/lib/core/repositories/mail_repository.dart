import 'package:material_ui/material_ui.dart';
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
  /// Fast list-view projection omitting `body_text` and `body_html`.
  /// Defaults to `getMessages` for backward compatibility with test fakes.
  Future<List<EmailMessage>> getMessagesSummary(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) => getMessages(filterId, limit: limit, offset: offset);
  /// Instant local DB detail fetch (never hits remote IMAP/POP3 servers).
  Future<EmailMessage?> getMessageDetail(String messageId) async => null;
  /// Flushes pending coalesced `.cst` writes to disk synchronously.
  Future<void> flushCst() async {}
  /// Cleans stale temporary scratch files (>1h old) safely.
  Future<int> cleanupTempFiles() async => 0;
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
    String? replyTo,
    DateTime? scheduledAt,
    String? identityName,
    String? identityEmail,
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
  Future<void> setOAuthClientSecret(String key, String secret) async {}
  Future<Map<String, dynamic>> discoverAccountConfig({
    required String email,
    String preferredProtocol = 'imap',
  }) async => {
    'email': email,
    'domain': email.contains('@') ? email.split('@').last : '',
    'found': false,
    'requires_manual': true,
    'provider_name': 'Manual Configuration',
    'source': 'manual',
    'confidence': 'low',
    'incoming_options': const [],
    'outgoing_options': const [],
    'mx_hosts': const [],
    'steps': const [],
  };
  Future<Map<String, dynamic>> validateAccountConfig(
    Map<String, dynamic> payload,
  ) async => throw UnimplementedError('validateAccountConfig not implemented');
  Future<EmailAccount> createAccountV2(Map<String, dynamic> payload) async =>
      addAccount(
        email: payload['email'] as String? ?? '',
        displayName: payload['display_name'] as String? ?? '',
        password: payload['incoming_password'] as String? ?? '',
        providerType: ProviderType.genericImap,
        incomingProtocol: payload['incoming_protocol'] as String? ?? 'imap',
        authMode: payload['incoming_auth_method'] as String? ?? 'password',
        imapHost: payload['incoming_host'] as String?,
        imapPort: payload['incoming_port'] as int?,
        imapSsl: payload['incoming_security'] == 'ssl_tls',
        smtpHost: payload['smtp_host'] as String?,
        smtpPort: payload['smtp_port'] as int?,
        smtpSsl: payload['smtp_security'] == 'ssl_tls',
      );
  Future<EmailAccount> updateAccountV2(Map<String, dynamic> payload) async =>
      updateAccount(
        id: payload['id'] as String? ?? '',
        displayName: payload['display_name'] as String?,
        password: payload['incoming_password'] as String?,
        providerType: payload['provider_name'] as String?,
        incomingProtocol: payload['incoming_protocol'] as String?,
        authMode: payload['incoming_auth_method'] as String?,
        imapHost: payload['incoming_host'] as String?,
        imapPort: payload['incoming_port'] as int?,
        imapSsl: payload['incoming_security'] == null
            ? null
            : payload['incoming_security'] == 'ssl_tls',
        smtpHost: payload['smtp_host'] as String?,
        smtpPort: payload['smtp_port'] as int?,
        smtpSsl: payload['smtp_security'] == null
            ? null
            : payload['smtp_security'] == 'ssl_tls',
        isActive: payload['is_active'] as bool?,
      );
  Future<Map<String, dynamic>> recoverCstStore([String path = '']) async =>
      const {};
  Future<List<String>> listCstBackups() async => const [];
  Future<Map<String, dynamic>> inspectStorageLayout() async => const {};
  Future<Map<String, dynamic>> migrateStorageLayout({
    bool dryRun = true,
  }) async => const {};
  Future<Map<String, dynamic>> getSyncPerformanceConfig([
    String accountId = '',
  ]) async => const {
    'scope': 'global',
    'has_override': false,
    'config': {
      'speed_mode': 'balanced',
      'initial_batch_size': 400,
      'background_batch_size': 150,
      'attachment_batch_size': 25,
      'max_concurrency': 2,
      'sync_interval_minutes': 5,
      'auto_retry': true,
      'retry_delay_ms': 2000,
      'exponential_backoff': true,
      'pause_sync': false,
      'background_sync_enabled': true,
      'attachment_priority': 'normal',
      'fetch_attachments_inline': false,
      'adaptive_batching': false,
    },
  };
  Future<Map<String, dynamic>> setSyncPerformanceConfig({
    String? accountId,
    Map<String, dynamic>? config,
  }) async => {
    'scope': accountId ?? 'global',
    'has_override': accountId != null && config != null,
    'config': config ?? const {},
  };
  Future<Map<String, dynamic>> getCleanupPolicy() async => const {
    'enabled': false,
    'retention_months': 24,
    'folders': ['inbox', 'sent', 'archive'],
    'exclude_starred': true,
    'exclude_important': true,
    'trash_retention_days': 30,
    'spam_retention_days': 30,
  };
  Future<Map<String, dynamic>> setCleanupPolicy(
    Map<String, dynamic> policy,
  ) async => policy;
  Future<Map<String, dynamic>> previewCleanupPolicy(
    Map<String, dynamic> policy,
  ) async => const {
    'regular_eligible': 0,
    'trash_eligible': 0,
    'spam_eligible': 0,
    'total_eligible': 0,
  };
  Future<Map<String, dynamic>> runCleanupPolicy(
    Map<String, dynamic> policy,
  ) async => const {
    'regular_deleted': 0,
    'trash_deleted': 0,
    'spam_deleted': 0,
    'total_deleted': 0,
  };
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

  Future<void> setMessagePinned(String messageId, bool isPinned) async {}
  Future<void> setMessageSnoozed(String messageId, DateTime? until) async {}
  Future<void> setMessageCategory(String messageId, String category) async {}
  Future<Map<String, dynamic>> analyzeMessageSecurity(String messageId) async =>
      const {'risk_level': 'safe', 'summary_warnings': []};
  Future<Map<String, dynamic>> getMessageHeaders(String messageId) async =>
      const {};
  Future<List<Map<String, dynamic>>> getSavedSearches() async => const [];
  Future<Map<String, dynamic>> saveSavedSearch(Map<String, dynamic> s) async =>
      s;
  Future<void> deleteSavedSearch(String id) async {}
  Future<List<Map<String, dynamic>>> getAccountIdentities(
    String accountId,
  ) async => const [];
  Future<Map<String, dynamic>> saveAccountIdentity(
    Map<String, dynamic> id,
  ) async => id;
  Future<void> deleteAccountIdentity(String id) async {}
  Future<List<Map<String, dynamic>>> getEmailTemplates() async => const [];
  Future<Map<String, dynamic>> saveEmailTemplate(
    Map<String, dynamic> tpl,
  ) async => tpl;
  Future<void> deleteEmailTemplate(String id) async {}
  Future<List<Map<String, dynamic>>> getEmailSignatures() async => const [];
  Future<Map<String, dynamic>> saveEmailSignature(
    Map<String, dynamic> sig,
  ) async => sig;
  Future<void> deleteEmailSignature(String id) async {}
  Future<Map<String, dynamic>> testRulePreview(Map<String, dynamic> rule) async =>
      const {'evaluated': 0, 'matched_count': 0, 'matches': []};
  Future<List<Map<String, dynamic>>> detectRuleConflicts() async => const [];
  Future<List<Map<String, dynamic>>> getRuleExecutionLogs({
    int limit = 100,
  }) async => const [];
  Future<String> exportRulesJson() async => '[]';
  Future<int> importRulesJson(String jsonText) async => 0;
  Future<List<Map<String, dynamic>>> getWorkflows() async => const [];
  Future<List<Map<String, dynamic>>> getWorkflowTemplates() async => const [];
  Future<Map<String, dynamic>> saveWorkflow(Map<String, dynamic> wf) async =>
      wf;
  Future<void> deleteWorkflow(String id) async {}
  Future<Map<String, dynamic>> runWorkflow(
    String workflowId,
    String messageId,
  ) async => const {};
  Future<List<Map<String, dynamic>>> getWorkflowExecutions({
    int limit = 50,
  }) async => const [];
  Future<Map<String, dynamic>> approveWorkflowExecution(String execId) async =>
      const {};
  Future<Map<String, dynamic>> getStorageDiagnostics() async => const {};
  Future<Map<String, dynamic>> getStorageInfo() async => const {};
  Future<Map<String, dynamic>> createCstStore(String path) async => const {};
  Future<Map<String, dynamic>> openCstStore(String path) async => const {};
  Future<Map<String, dynamic>> backupCstStore([String dest = '']) async =>
      const {};
  Future<Map<String, dynamic>> cleanupOrphanedFiles() async => const {};
  Future<Map<String, dynamic>> migrateToCst([String dest = '']) async =>
      const {};
  Future<Map<String, dynamic>> exportCstStore(String dest) async => const {};
  Future<Map<String, dynamic>> validateCstStore(String path) async => const {};
  Future<Map<String, dynamic>> restoreCstStore(String path) async => const {};
  Future<String?> pickCstFile({String title = 'Select .cst Storage File'}) async =>
      null;
  Future<String?> pickStorageDirectory() async => null;
  Future<Map<String, dynamic>> getSearchDiagnostics() async => const {};
  Future<int> rebuildSearchIndex() async => 0;
  Future<List<Map<String, dynamic>>> getContactGroups() async => const [];
  Future<Map<String, dynamic>> saveContactGroup(
    Map<String, dynamic> grp,
  ) async => grp;
  Future<void> deleteContactGroup(String id) async {}
  Future<int> extractContactsFromMail() async => 0;
}

class NativeMailRepository implements MailRepository {
  final NativeMailService _service;

  NativeMailRepository([NativeMailService? service])
    : _service = service ?? NativeMailService.instance;

  @override
  Future<void> initialize() => _service.init();

  @override
  Future<String?> getOAuthClientSecret(String key) =>
      _service.getOAuthClientSecret(key);

  @override
  Future<void> setOAuthClientSecret(String key, String secret) =>
      _service.setOAuthClientSecret(key, secret);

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
  Future<List<EmailMessage>> getMessagesSummary(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) => _service.getMessagesSummary(filterId, limit: limit, offset: offset);

  @override
  Future<EmailMessage?> getMessageDetail(String messageId) =>
      _service.getMessageDetail(messageId);

  @override
  Future<void> flushCst() => _service.flushCst();

  @override
  Future<int> cleanupTempFiles() => _service.cleanupTempFiles();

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
    String? replyTo,
    DateTime? scheduledAt,
    String? identityName,
    String? identityEmail,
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
      replyTo: replyTo,
      scheduledAt: scheduledAt,
      identityName: identityName,
      identityEmail: identityEmail,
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

  @override
  Future<void> setMessagePinned(String messageId, bool isPinned) =>
      _service.setMessagePinned(messageId, isPinned);
  @override
  Future<void> setMessageSnoozed(String messageId, DateTime? until) =>
      _service.setMessageSnoozed(messageId, until);
  @override
  Future<void> setMessageCategory(String messageId, String category) =>
      _service.setMessageCategory(messageId, category);
  @override
  Future<Map<String, dynamic>> analyzeMessageSecurity(String messageId) =>
      _service.analyzeMessageSecurity(messageId);
  @override
  Future<Map<String, dynamic>> getMessageHeaders(String messageId) =>
      _service.getMessageHeaders(messageId);
  @override
  Future<List<Map<String, dynamic>>> getSavedSearches() =>
      _service.getSavedSearches();
  @override
  Future<Map<String, dynamic>> saveSavedSearch(Map<String, dynamic> s) =>
      _service.saveSavedSearch(s);
  @override
  Future<void> deleteSavedSearch(String id) => _service.deleteSavedSearch(id);
  @override
  Future<List<Map<String, dynamic>>> getAccountIdentities(String accountId) =>
      _service.getAccountIdentities(accountId);
  @override
  Future<Map<String, dynamic>> saveAccountIdentity(Map<String, dynamic> id) =>
      _service.saveAccountIdentity(id);
  @override
  Future<void> deleteAccountIdentity(String id) =>
      _service.deleteAccountIdentity(id);
  @override
  Future<List<Map<String, dynamic>>> getEmailTemplates() =>
      _service.getEmailTemplates();
  @override
  Future<Map<String, dynamic>> saveEmailTemplate(Map<String, dynamic> tpl) =>
      _service.saveEmailTemplate(tpl);
  @override
  Future<void> deleteEmailTemplate(String id) =>
      _service.deleteEmailTemplate(id);
  @override
  Future<List<Map<String, dynamic>>> getEmailSignatures() =>
      _service.getEmailSignatures();
  @override
  Future<Map<String, dynamic>> saveEmailSignature(Map<String, dynamic> sig) =>
      _service.saveEmailSignature(sig);
  @override
  Future<void> deleteEmailSignature(String id) =>
      _service.deleteEmailSignature(id);
  @override
  Future<Map<String, dynamic>> testRulePreview(Map<String, dynamic> rule) =>
      _service.testRulePreview(rule);
  @override
  Future<List<Map<String, dynamic>>> detectRuleConflicts() =>
      _service.detectRuleConflicts();
  @override
  Future<List<Map<String, dynamic>>> getRuleExecutionLogs({int limit = 100}) =>
      _service.getRuleExecutionLogs(limit: limit);
  @override
  Future<String> exportRulesJson() => _service.exportRulesJson();
  @override
  Future<int> importRulesJson(String jsonText) =>
      _service.importRulesJson(jsonText);
  @override
  Future<List<Map<String, dynamic>>> getWorkflows() => _service.getWorkflows();
  @override
  Future<List<Map<String, dynamic>>> getWorkflowTemplates() =>
      _service.getWorkflowTemplates();
  @override
  Future<Map<String, dynamic>> saveWorkflow(Map<String, dynamic> wf) =>
      _service.saveWorkflow(wf);
  @override
  Future<void> deleteWorkflow(String id) => _service.deleteWorkflow(id);
  @override
  Future<Map<String, dynamic>> runWorkflow(
    String workflowId,
    String messageId,
  ) => _service.runWorkflow(workflowId, messageId);
  @override
  Future<List<Map<String, dynamic>>> getWorkflowExecutions({int limit = 50}) =>
      _service.getWorkflowExecutions(limit: limit);
  @override
  Future<Map<String, dynamic>> approveWorkflowExecution(String execId) =>
      _service.approveWorkflowExecution(execId);
  @override
  Future<Map<String, dynamic>> getStorageDiagnostics() =>
      _service.getStorageDiagnostics();
  @override
  Future<Map<String, dynamic>> getStorageInfo() => _service.getStorageInfo();
  @override
  Future<Map<String, dynamic>> createCstStore(String path) =>
      _service.createCstStore(path);
  @override
  Future<Map<String, dynamic>> openCstStore(String path) =>
      _service.openCstStore(path);
  @override
  Future<Map<String, dynamic>> backupCstStore([String dest = '']) =>
      _service.backupCstStore(dest);
  @override
  Future<Map<String, dynamic>> cleanupOrphanedFiles() =>
      _service.cleanupOrphanedFiles();
  @override
  Future<Map<String, dynamic>> migrateToCst([String dest = '']) =>
      _service.migrateToCst(dest);
  @override
  Future<Map<String, dynamic>> exportCstStore(String dest) =>
      _service.exportCstStore(dest);
  @override
  Future<Map<String, dynamic>> validateCstStore(String path) =>
      _service.validateCstStore(path);
  @override
  Future<Map<String, dynamic>> restoreCstStore(String path) =>
      _service.restoreCstStore(path);
  @override
  Future<Map<String, dynamic>> discoverAccountConfig({
    required String email,
    String preferredProtocol = 'imap',
  }) => _service.discoverAccountConfig(
    email: email,
    preferredProtocol: preferredProtocol,
  );
  @override
  Future<Map<String, dynamic>> validateAccountConfig(
    Map<String, dynamic> payload,
  ) => _service.validateAccountConfig(payload);
  @override
  Future<EmailAccount> createAccountV2(Map<String, dynamic> payload) =>
      _service.createAccountV2(payload);
  @override
  Future<EmailAccount> updateAccountV2(Map<String, dynamic> payload) =>
      _service.updateAccountV2(payload);
  @override
  Future<Map<String, dynamic>> recoverCstStore([String path = '']) =>
      _service.recoverCstStore(path);
  @override
  Future<List<String>> listCstBackups() => _service.listCstBackups();
  @override
  Future<Map<String, dynamic>> inspectStorageLayout() =>
      _service.inspectStorageLayout();
  @override
  Future<Map<String, dynamic>> migrateStorageLayout({bool dryRun = true}) =>
      _service.migrateStorageLayout(dryRun: dryRun);
  @override
  Future<Map<String, dynamic>> getSyncPerformanceConfig([
    String accountId = '',
  ]) => _service.getSyncPerformanceConfig(accountId);
  @override
  Future<Map<String, dynamic>> setSyncPerformanceConfig({
    String? accountId,
    Map<String, dynamic>? config,
  }) => _service.setSyncPerformanceConfig(accountId: accountId, config: config);
  @override
  Future<Map<String, dynamic>> getCleanupPolicy() =>
      _service.getCleanupPolicy();
  @override
  Future<Map<String, dynamic>> setCleanupPolicy(Map<String, dynamic> policy) =>
      _service.setCleanupPolicy(policy);
  @override
  Future<Map<String, dynamic>> previewCleanupPolicy(
    Map<String, dynamic> policy,
  ) => _service.previewCleanupPolicy(policy);
  @override
  Future<Map<String, dynamic>> runCleanupPolicy(Map<String, dynamic> policy) =>
      _service.runCleanupPolicy(policy);
  @override
  Future<String?> pickCstFile({String title = 'Select .cst Storage File'}) =>
      _service.pickLocalFile(
        title: title,
        filter: 'Celestial Storage (*.cst)\x00*.cst\x00All files (*.*)\x00*.*\x00\x00',
      );
  @override
  Future<String?> pickStorageDirectory() => _service.pickLocalDirectory();
  @override
  Future<Map<String, dynamic>> getSearchDiagnostics() =>
      _service.getSearchDiagnostics();
  @override
  Future<int> rebuildSearchIndex() => _service.rebuildSearchIndex();
  @override
  Future<List<Map<String, dynamic>>> getContactGroups() =>
      _service.getContactGroups();
  @override
  Future<Map<String, dynamic>> saveContactGroup(Map<String, dynamic> grp) =>
      _service.saveContactGroup(grp);
  @override
  Future<void> deleteContactGroup(String id) =>
      _service.deleteContactGroup(id);
  @override
  Future<int> extractContactsFromMail() => _service.extractContactsFromMail();
}

final mailRepositoryProvider = Provider<MailRepository>((ref) {
  return NativeMailRepository();
});
