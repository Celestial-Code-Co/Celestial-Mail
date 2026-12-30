import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:celestial_mail/core/html/html_sanitizer.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/models/email_folder.dart';
import 'package:celestial_mail/core/models/email_message.dart';
import 'package:celestial_mail/core/models/email_tag.dart';
import 'package:celestial_mail/core/models/sync_status.dart';
import 'package:celestial_mail/core/repositories/mail_repository.dart';
import 'package:celestial_mail/core/theme/celestial_colors.dart';
import 'package:celestial_mail/features/mail/mail_provider.dart';
import 'package:celestial_mail/features/mail/reading_pane_view.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';

import 'helpers/mock_local_notifier_channel.dart';

// Valid 1x1 PNG bytes for testing inline CID & oversized attribute containment.
final List<int> _samplePngBytes = base64Decode(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
);

class _ReadingPaneFakeRepo extends MailRepository {
  final Map<String, String> settings = {
    'sync_interval': 'Manual only',
    'block_remote_images': 'true',
    'remote_image_policy': 'ask',
    'block_tracking': 'true',
  };
  List<EmailMessage> messages;
  int fetchBodyCalls = 0;
  bool failNextFetch = false;
  EmailMessage? hydratedBodyOverride;
  Completer<EmailMessage>? pendingFetchCompleter;

  _ReadingPaneFakeRepo({required this.messages});

  @override
  Future<void> initialize() async {}

  @override
  Future<List<EmailAccount>> getAccounts() async => const [
    EmailAccount(
      id: 'acc_1',
      displayName: 'Alex',
      emailAddress: 'alex@example.com',
      providerType: ProviderType.genericImap,
      authMode: AuthMode.plainPassword,
      incomingProtocol: 'imap',
      folders: [
        EmailFolder(
          id: 'uf_inbox',
          accountId: 'acc_1',
          name: 'Inbox',
          type: FolderType.inbox,
        ),
      ],
    ),
  ];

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
  }) async => (await getAccounts()).first;

  @override
  Future<void> removeAccount(String accountId) async {}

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
  }) async => (await getAccounts()).first;

  @override
  Future<List<EmailFolder>> getAccountFolders(String accountId) async =>
      (await getAccounts()).first.folders;

  @override
  Future<MailboxCounts> getMailboxCounts() async => const MailboxCounts();

  @override
  Future<List<EmailMessage>> getMessages(
    String filterId, {
    int limit = 200,
    int offset = 0,
  }) async => messages;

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
  }) async => const [];

  @override
  Future<AccountSyncResult> syncAccount(String accountId) async =>
      AccountSyncResult(
        accountId: accountId,
        state: SyncConnectionState.upToDate,
        message: 'Up to date',
        timestamp: DateTime.now(),
      );

  @override
  Future<List<SyncDiagnosticRecord>> getSyncDiagnostics(
    String accountId,
  ) async => const [];

  @override
  SyncProgressSnapshot getSyncProgress() => const SyncProgressSnapshot();

  @override
  Future<void> setDownloadSpeedLimit(int bytesPerSec) async {}

  @override
  Future<EmailMessage> fetchMessageBody(String messageId) async {
    fetchBodyCalls++;
    if (pendingFetchCompleter != null) {
      return pendingFetchCompleter!.future;
    }
    if (failNextFetch) {
      throw Exception('IMAP connection timed out');
    }
    if (hydratedBodyOverride != null) {
      return hydratedBodyOverride!;
    }
    return messages.firstWhere((m) => m.id == messageId);
  }

  @override
  Future<void> startIdleWatchers() async {}

  @override
  List<String> pollIdleUpdates() => const [];

  @override
  Future<void> cancelSync([String? accountId]) async {}

  @override
  Future<InternetSpeedProbeResult> measureNetworkSpeed({
    required String downloadUrl,
    String? uploadUrl,
    int uploadBytes = 262144,
  }) async =>
      InternetSpeedProbeResult(enabled: false, measuredAt: DateTime.now());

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
  }) async => throw UnimplementedError();

  @override
  Future<EmailMessage> saveDraft({
    String? id,
    required String accountId,
    required List<String> to,
    List<String> cc = const [],
    List<String> bcc = const [],
    required String subject,
    required String bodyText,
  }) async => throw UnimplementedError();

  @override
  Future<void> markRead(String messageId, bool isRead) async {}

  @override
  Future<void> setStarred(String messageId, bool isStarred) async {}

  @override
  Future<void> setImportant(String messageId, bool isImportant) async {}

  @override
  Future<String> moveMessage(String messageId, String targetFolderId) async =>
      targetFolderId;

  @override
  Future<void> deleteMessage(String messageId) async {}

  @override
  Future<List<EmailTag>> getTags() async => const [];

  @override
  Future<EmailTag> saveTag({
    String? id,
    required String name,
    required Color color,
  }) async => EmailTag(id: id ?? 't', name: name, color: color);

  @override
  Future<bool> toggleMessageTag(String messageId, String tagId) async => true;

  @override
  Future<Map<String, String>> getSettings() async =>
      Map<String, String>.from(settings);

  @override
  Future<void> setSetting(String key, String value) async {
    settings[key] = value;
  }

  @override
  Future<void> setMessageCategory(String messageId, String category) async {}

  @override
  Future<List<Map<String, dynamic>>> getMailRules() async => const [];

  @override
  Future<void> saveMailRule(Map<String, dynamic> ruleJson) async {}

  @override
  Future<void> deleteMailRule(String ruleId) async {}

  @override
  Future<void> reorderMailRules(List<String> orderedIds) async {}

  @override
  Future<Map<String, dynamic>> applyMailRules({
    required String scope,
    String? folderId,
    String? accountId,
    List<String> messageIds = const [],
  }) async => const {};

  @override
  Future<Map<String, dynamic>> testRulePreview(
    Map<String, dynamic> rule,
  ) async => const {};

  @override
  Future<String?> pickLocalFile() async => null;
}

Widget _buildReadingPaneHarness({
  required _ReadingPaneFakeRepo repo,
  required double width,
  bool isDark = true,
}) {
  return ProviderScope(
    overrides: [mailRepositoryProvider.overrideWithValue(repo)],
    child: MaterialApp(
      theme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.light,
        extensions: const [CelestialThemeVariant(isAmoled: false)],
      ),
      darkTheme: ThemeData(
        useMaterial3: true,
        brightness: Brightness.dark,
        extensions: const [CelestialThemeVariant(isAmoled: false)],
      ),
      themeMode: isDark ? ThemeMode.dark : ThemeMode.light,
      home: Scaffold(
        body: SizedBox(
          width: width,
          height: 800,
          child: const ReadingPaneView(),
        ),
      ),
    ),
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  mockLocalNotifierChannel();

  test(
    'HtmlSanitizer adapts white backgrounds and dark text for dark theme while preserving CTAs and security isolation',
    () async {
      final tempDir = await Directory.systemTemp.createTemp('cid_test_');
      addTearDown(() async {
        if (await tempDir.exists()) await tempDir.delete(recursive: true);
      });
      final cidFile = File('${tempDir.path}${Platform.pathSeparator}logo.png');
      await cidFile.writeAsBytes(_samplePngBytes);

      const rawHtml = '''
<!DOCTYPE html>
<html>
<head>
  <script>alert("xss")</script>
  <style>
    .card { background-color: #ffffff; color: #111111; }
    .evil { list-style-image: url(https://evil.example.com/leak.png); }
  </style>
</head>
<body bgcolor="#ffffff" style="background-color: #ffffff; color: #000000;">
  <table role="presentation" width="800" bgcolor="#ffffff">
    <tr>
      <td>
        <div style="background: #fafafa; padding: 20px 240px;">
          <h1 style="color: #111111;">Welcome to Celestial</h1>
          <p style="color: #333333;">Dark text on adapted background.</p>
          <a href="https://example.com/open" style="background-color: #0a84ff; color: #ffffff;">Open App</a>
          <a href="https://example.com/warn" style="background-color: #facc15; color: #111827;">Claim</a>
          <a href="java&#x09;script:alert(1)" onclick="steal()">Bad Link</a>
          <img src="cid:logo@example.com" alt="Logo" />
          <img src="file:///C:/Users/victim/secret.png" alt="LocalSecret" />
          <img src="https://track.example.com/open.gif" width="1" height="1" />
          <form action="https://phish.example.com"><input type="password" /></form>
        </div>
      </td>
    </tr>
  </table>
  <table>
    <thead>
      <tr><th>Item</th><th>Qty</th><th>Price</th></tr>
    </thead>
    <tbody>
      <tr><td>Pro Plan</td><td>1</td><td>\$12.00</td></tr>
    </tbody>
  </table>
</body>
</html>
''';

      final result = HtmlSanitizer.sanitizeDetailed(
        rawHtml,
        blockRemoteImages: true,
        blockTracking: true,
        inlineCids: {'<logo@example.com>': cidFile.path},
        adaptDarkTheme: true,
      );

      // Security checks
      expect(result.html, isNot(contains('<script')));
      expect(result.html, isNot(contains('onclick')));
      expect(result.html, isNot(contains('javascript:')));
      expect(result.html, isNot(contains('file:///')));
      expect(result.html, isNot(contains('list-style-image')));
      expect(result.html, isNot(contains('<form')));
      expect(result.trackingPixelsBlocked, 1);

      // Dark mode background & text color adaptation
      expect(result.html, isNot(contains('#ffffff;')));
      expect(result.html, isNot(contains('#fafafa')));
      expect(result.html, contains('color: #f5f5f7'));
      // Preserved blue CTA button and white text
      expect(result.html, contains('background-color: #0a84ff'));
      expect(result.html, contains('color: #ffffff'));
      // Preserved bright yellow button keeps dark contrasting text
      expect(result.html, contains('background-color: #facc15'));
      expect(result.html, contains('color: #111827'));

      // Inline CID resolved
      expect(result.html, contains('data:image/png;base64,'));

      // Layout wrapper table flattened, data table preserved
      expect(result.html, contains('<table>'));
      expect(result.html, contains('<th>Item</th>'));
      expect(result.html, contains('Pro Plan'));
    },
  );

  testWidgets(
    'ReadingPaneView renders wide tables, oversized images, and white-bg HTML in a narrow dark pane without overflow',
    (WidgetTester tester) async {
      final b64Png = base64Encode(_samplePngBytes);
      final msg = EmailMessage(
        id: 'msg_rich_1',
        accountId: 'acc_1',
        folderId: 'uf_inbox',
        senderName: 'Billing Team',
        senderAddress: 'billing@example.com',
        toRecipients: const ['alex@example.com'],
        subject: 'Monthly Invoice & Usage Summary',
        snippet: 'Your invoice is ready.',
        bodyText: 'Fallback invoice text.',
        bodyHtml: '''
<body bgcolor="#ffffff" style="background-color: #ffffff; color: #111111;">
  <div style="background-color: #ffffff; padding: 16px;">
    <h2 style="color: #111111;">Invoice #INV-2026-09</h2>
    <p style="color: #222222;">Here is your itemized usage report with a <a href="https://example.com/invoice">billing link</a>.</p>
    <img src="data:image/png;base64,$b64Png" width="1200" height="600" alt="Banner" />
    <table>
      <thead>
        <tr>
          <th>Service</th>
          <th>Region</th>
          <th>Usage</th>
          <th>Unit</th>
          <th>Rate</th>
          <th>Total</th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td colspan="6" style="background-color: #eff6ff; color: #1e40af;">Compute & Storage Breakdown</td>
        </tr>
        <tr>
          <td>Storage</td>
          <td>us-east-1</td>
          <td>250</td>
          <td>GB</td>
          <td>\$0.02</td>
          <td>\$5.00</td>
        </tr>
      </tbody>
    </table>
    <pre>curl -X GET https://api.example.com/v1/invoices/INV-2026-09/very-long-unbroken-path-segment-that-must-not-overflow</pre>
    <img src="https://cdn.example.com/promo.png" alt="Promo" />
  </div>
</body>
''',
        timestamp: DateTime(2026, 12, 17, 14, 30),
        hasExternalImages: true,
        attachments: const [
          EmailAttachment(
            id: 'att_1',
            fileName: 'invoice.pdf',
            fileSizeBytes: 120400,
            mimeType: 'application/pdf',
          ),
        ],
      );

      final repo = _ReadingPaneFakeRepo(messages: [msg]);
      await tester.pumpWidget(_buildReadingPaneHarness(repo: repo, width: 420));
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(find.text('Monthly Invoice & Usage Summary'), findsOneWidget);
      expect(
        find.text('Remote images are blocked to protect your privacy.'),
        findsOneWidget,
      );
      expect(find.text('Download images'), findsOneWidget);
      expect(find.text('Service'), findsOneWidget);
      expect(find.text('Compute & Storage Breakdown'), findsOneWidget);
      expect(find.text('invoice.pdf'), findsOneWidget);
    },
  );

  testWidgets(
    'ReadingPaneView renders plain-text emails with quotes and shows loading & error retry states',
    (WidgetTester tester) async {
      final plainMsg = EmailMessage(
        id: 'plain_1',
        accountId: 'acc_1',
        folderId: 'uf_inbox',
        senderName: 'Sam',
        senderAddress: 'sam@example.com',
        toRecipients: const ['alex@example.com'],
        subject: 'Design Notes',
        snippet: 'See the link below',
        bodyText:
            'Hi Alex,\n\nCheck https://example.com/docs for details.\n\n> Previous quoted reply\n> Second line',
        timestamp: DateTime(2026, 12, 17, 14, 0),
      );
      final emptyRemoteMsg = EmailMessage(
        id: 'msg_pending_body',
        accountId: 'acc_1',
        folderId: 'uf_inbox',
        senderName: 'Server',
        senderAddress: 'noreply@example.com',
        toRecipients: const ['alex@example.com'],
        subject: 'Remote Hydrated Email',
        snippet: 'Pending body...',
        bodyText: '',
        bodyHtml: null,
        timestamp: DateTime(2026, 12, 17, 13, 0),
      );

      final repo = _ReadingPaneFakeRepo(messages: [plainMsg, emptyRemoteMsg]);

      await tester.pumpWidget(_buildReadingPaneHarness(repo: repo, width: 520));
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(find.text('Design Notes'), findsOneWidget);
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is SelectableText &&
              (w.textSpan?.toPlainText().contains('https://example.com/docs') ??
                  false),
        ),
        findsOneWidget,
      );

      // Select message whose body needs hydration -> shows loading state while pending
      final completer = Completer<EmailMessage>();
      repo.pendingFetchCompleter = completer;
      final container = ProviderScope.containerOf(
        tester.element(find.byType(ReadingPaneView)),
      );
      container.read(mailProvider.notifier).selectMessage(emptyRemoteMsg);
      await tester.pump();

      expect(find.text('Loading message content…'), findsOneWidget);

      // Fail pending fetch -> shows error + Retry
      repo.pendingFetchCompleter = null;
      repo.failNextFetch = true;
      completer.completeError(Exception('IMAP connection timed out'));
      await tester.pumpAndSettle();

      expect(find.textContaining('Failed to load message body'), findsOneWidget);
      expect(find.text('Retry'), findsOneWidget);

      // Succeed on retry
      repo.failNextFetch = false;
      repo.hydratedBodyOverride = EmailMessage(
        id: emptyRemoteMsg.id,
        accountId: emptyRemoteMsg.accountId,
        folderId: emptyRemoteMsg.folderId,
        senderName: emptyRemoteMsg.senderName,
        senderAddress: emptyRemoteMsg.senderAddress,
        toRecipients: emptyRemoteMsg.toRecipients,
        subject: emptyRemoteMsg.subject,
        snippet: emptyRemoteMsg.snippet,
        bodyText: 'Hydrated plain body',
        bodyHtml:
            '<blockquote><p>Quoted context</p></blockquote><ul><li>First item</li><li>Second item</li></ul><hr><p>Hydrated <strong>HTML</strong> body</p>',
        timestamp: emptyRemoteMsg.timestamp,
      );

      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(repo.fetchBodyCalls, greaterThanOrEqualTo(2));
      expect(
        find.byWidgetPredicate(
          (w) =>
              (w is Text && (w.data ?? '').contains('Hydrated')) ||
              (w is RichText && w.text.toPlainText().contains('Hydrated')),
        ),
        findsAtLeastNWidgets(1),
      );
    },
  );

  testWidgets(
    'ReadingPaneView handles HTML with only comments by falling back to plain text and toggles Download images',
    (WidgetTester tester) async {
      final emptyHtmlWithText = EmailMessage(
        id: 'm_fallback',
        accountId: 'acc_1',
        folderId: 'uf_inbox',
        senderName: 'Mailer',
        senderAddress: 'news@example.com',
        toRecipients: const ['alex@example.com'],
        subject: 'Comment-only HTML fallback',
        snippet: 'Plain fallback',
        bodyText: 'Visible plain text fallback content.',
        bodyHtml: '<html><body><!-- empty shell --></body></html>',
        timestamp: DateTime(2026, 12, 17, 15, 0),
      );

      final repo = _ReadingPaneFakeRepo(messages: [emptyHtmlWithText]);
      await tester.pumpWidget(
        _buildReadingPaneHarness(repo: repo, width: 480, isDark: false),
      );
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is SelectableText &&
              (w.textSpan
                      ?.toPlainText()
                      .contains('Visible plain text fallback content.') ??
                  false),
        ),
        findsOneWidget,
      );
    },
  );
}
