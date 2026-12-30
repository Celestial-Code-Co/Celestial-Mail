import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_html/flutter_html.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:html/dom.dart' as dom;
import 'package:intl/intl.dart';
import 'package:pasteboard/pasteboard.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../core/calendar/ics_helper.dart';
import '../../core/html/html_sanitizer.dart';
import '../../core/images/image_cache_service.dart';
import '../../core/models/calendar_event.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/theme_provider.dart';
import '../../core/models/email_account.dart';
import '../../core/models/email_message.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/widgets/celestial_components.dart';
import '../accounts/account_setup_dialog.dart';
import '../navigation/navigation_provider.dart';
import 'mail_provider.dart';
import 'rules_dialog.dart';
import 'widgets/attachment_card.dart';
import 'widgets/message_header_card.dart';

/// Right panel Reading Pane preserving the approved layout:
/// - Action bar: Archive, Delete, Tag, Reply, More options
/// - Tag pills, Subject, Sender details, Privacy banner, Message body, Attachments, Inline reply
class ReadingPaneView extends ConsumerStatefulWidget {
  const ReadingPaneView({super.key});

  @override
  ConsumerState<ReadingPaneView> createState() => _ReadingPaneViewState();
}

class _ReadingPaneViewState extends ConsumerState<ReadingPaneView> {
  bool _isInlineReplyOpen = false;
  bool _isReplyAll = false;
  bool _isSendingReply = false;
  String _imagePolicy = 'ask'; // 'always' | 'ask' | 'never'
  Set<String> _imageAllowList = {};
  final TextEditingController _replyController = TextEditingController();
  String? _hydratedImagesKey;
  String? _hydratedHtml;
  bool _isLoadingRemoteImages = false;
  List<String> _failedImageUrls = const [];
  String? _lastRenderedMessageId;
  String? _sanitizedCacheKey;
  String? _sanitizedCacheHtml;
  List<String> _suspiciousLinks = const [];
  bool _isRecipientDetailsExpanded = false;

  Future<void> _ensureRemoteImagesHydrated(
    EmailMessage msg,
    String sanitizedHtml, {
    bool forceRetry = false,
  }) async {
    final key = '${msg.id}:${sanitizedHtml.length}:${sanitizedHtml.hashCode}';
    if (!forceRetry && _hydratedImagesKey == key) return;
    _hydratedImagesKey = key;
    if (mounted) {
      setState(() {
        _isLoadingRemoteImages = true;
        _failedImageUrls = const [];
      });
    }
    final result = await ImageCacheService.instance.hydrateHtmlRemoteImages(
      sanitizedHtml,
      forceRetry: forceRetry,
    );
    if (!mounted || _hydratedImagesKey != key) return;
    setState(() {
      _hydratedHtml = result.html;
      _isLoadingRemoteImages = false;
      _failedImageUrls = result.failedUrls;
    });
  }

  @override
  void initState() {
    super.initState();
    _loadImagePolicySettings();
  }

  Future<void> _loadImagePolicySettings() async {
    try {
      final s = await ref.read(mailRepositoryProvider).getSettings();
      if (!mounted) return;
      final policy =
          s['remote_image_policy'] ??
          (s['block_remote_images'] == 'false' ? 'always' : 'ask');
      Set<String> allowed = {};
      final rawList = s['remote_image_allowlist'];
      if (rawList != null && rawList.trim().isNotEmpty) {
        try {
          allowed = (jsonDecode(rawList) as List<dynamic>)
              .map((e) => e.toString().toLowerCase())
              .toSet();
        } catch (_) {}
      }
      setState(() {
        _imagePolicy = policy;
        _imageAllowList = allowed;
      });
    } catch (_) {}
  }

  bool _isAllowedLocalImagePath(String filePath, EmailMessage msg) {
    if (ImageCacheService.instance.isPathInCache(filePath)) {
      return true;
    }
    try {
      final target = File(filePath).absolute.path.toLowerCase();
      for (final p in msg.inlineCids.values) {
        if (p.isNotEmpty && File(p).absolute.path.toLowerCase() == target) {
          return true;
        }
      }
      for (final att in msg.attachments) {
        final p = att.localPath;
        if (p != null &&
            p.isNotEmpty &&
            File(p).absolute.path.toLowerCase() == target) {
          return true;
        }
      }
    } catch (_) {}
    return false;
  }

  double? _parseCssDimension(String? style, String propName) {
    if (style == null || style.isEmpty) return null;
    final m = RegExp(
      '(?:^|;)\\s*$propName\\s*:\\s*([0-9.]+)\\s*(?:px)?\\s*(?:;|\$)',
      caseSensitive: false,
    ).firstMatch(style);
    return m != null ? double.tryParse(m.group(1)!) : null;
  }

  Future<void> _openExternalLink(String? rawUrl) async {
    final trimmed = (rawUrl ?? '').trim();
    if (trimmed.isEmpty || trimmed == '#') return;
    final uri = Uri.tryParse(trimmed);
    if (uri == null) return;
    final scheme = uri.scheme.toLowerCase();
    if (scheme != 'http' &&
        scheme != 'https' &&
        scheme != 'mailto' &&
        scheme != 'tel') {
      return;
    }

    final isSuspicious =
        _suspiciousLinks.contains(trimmed) ||
        trimmed.toLowerCase().contains('xn--') ||
        RegExp(r'^https?://\d{1,3}(\.\d{1,3}){3}').hasMatch(trimmed);

    if (isSuspicious && mounted) {
      final palette = CelestialThemePalette.of(context);
      final proceed = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          backgroundColor: palette.content,
          title: const Text('Suspicious Link Warning'),
          content: Text(
            'This link uses an IP address or punycode domain:\n\n$trimmed\n\nDo you want to open it in your browser?',
            style: TextStyle(color: palette.textSecondary, fontSize: 13),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Open Link'),
            ),
          ],
        ),
      );
      if (proceed != true) return;
    }

    try {
      final launched = await launchUrl(
        uri,
        mode: LaunchMode.externalApplication,
      );
      if (!launched && mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open link: $trimmed')),
        );
      }
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open link: $trimmed')),
        );
      }
    }
  }

  Widget _buildEmailImageWidget(
    ExtensionContext extensionContext,
    CelestialThemePalette palette,
    double maxContentWidth,
    EmailMessage msg,
  ) {
    final attrs = extensionContext.attributes;
    final src = (attrs['src'] ?? '').trim();
    final alt = (attrs['alt'] ?? '').trim();
    final inlineStyle = attrs['style'];
    final widthAttr =
        double.tryParse((attrs['width'] ?? '').replaceAll('px', '').trim()) ??
        _parseCssDimension(inlineStyle, 'width');
    final heightAttr =
        double.tryParse((attrs['height'] ?? '').replaceAll('px', '').trim()) ??
        _parseCssDimension(inlineStyle, 'height');

    final maxW = maxContentWidth.clamp(120.0, 760.0);
    double? safeWidth;
    double? safeHeight;
    if (widthAttr != null && widthAttr > 0) {
      if (widthAttr > maxW) {
        safeWidth = maxW;
        if (heightAttr != null && heightAttr > 0) {
          final scale = maxW / widthAttr;
          safeHeight = (heightAttr * scale).clamp(1.0, 800.0);
        }
      } else {
        safeWidth = widthAttr.clamp(1.0, maxW);
        if (heightAttr != null && heightAttr > 0) {
          safeHeight = heightAttr.clamp(1.0, 800.0);
        }
      }
    } else if (heightAttr != null && heightAttr > 0) {
      safeHeight = heightAttr.clamp(1.0, 720.0);
    }

    Widget wrapImage(Widget img) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxW, maxHeight: 720),
          child: img,
        ),
      );
    }

    if (src.startsWith('data:image/')) {
      final b64Index = src.indexOf('base64,');
      if (b64Index != -1 && !src.startsWith('data:image/svg+xml')) {
        try {
          final bytes = base64Decode(src.substring(b64Index + 7).trim());
          return wrapImage(
            Image.memory(
              bytes,
              width: safeWidth,
              height: safeHeight,
              fit: BoxFit.scaleDown,
              errorBuilder: (_, _, _) => alt.isEmpty
                  ? const SizedBox.shrink()
                  : Text(alt, style: TextStyle(color: palette.muted, fontSize: 12)),
            ),
          );
        } catch (_) {}
      }
      return alt.isEmpty
          ? const SizedBox.shrink()
          : Text(alt, style: TextStyle(color: palette.muted, fontSize: 12));
    }

    if (src.startsWith('file://')) {
      try {
        final filePath = Uri.parse(src).toFilePath();
        if (_isAllowedLocalImagePath(filePath, msg)) {
          final file = File(filePath);
          if (file.existsSync()) {
            return wrapImage(
              Image.file(
                file,
                width: safeWidth,
                height: safeHeight,
                fit: BoxFit.scaleDown,
                errorBuilder: (_, _, _) => alt.isEmpty
                    ? const SizedBox.shrink()
                    : Text(
                        alt,
                        style: TextStyle(color: palette.muted, fontSize: 12),
                      ),
              ),
            );
          }
        }
      } catch (_) {}
    }

    if (src.startsWith('http://') || src.startsWith('https://') || src.startsWith('//')) {
      final cached = ImageCacheService.instance.getCachedImageSync(src);
      if (cached != null && cached.isValid && cached.localPath != null) {
        final file = File(cached.localPath!);
        if (file.existsSync()) {
          return wrapImage(
            Image.file(
              file,
              width: safeWidth,
              height: safeHeight,
              fit: BoxFit.scaleDown,
              errorBuilder: (_, _, _) => alt.isEmpty
                  ? const SizedBox.shrink()
                  : Text(alt, style: TextStyle(color: palette.muted, fontSize: 12)),
            ),
          );
        }
      }
      // Hide 1x1 / tiny tracking/spacer pixels rather than drawing dark grey boxes.
      if ((widthAttr != null && widthAttr <= 4) ||
          (heightAttr != null && heightAttr <= 4)) {
        return const SizedBox.shrink();
      }
      // Waiting for ImageCacheService validation & caching; keep indicator compact.
      final double placeholderW = widthAttr != null
          ? widthAttr.clamp(24.0, math.min(480.0, maxW)).toDouble()
          : math.min(96.0, maxW);
      final double placeholderH = heightAttr != null
          ? heightAttr.clamp(24.0, 260.0).toDouble()
          : 36.0;
      return Container(
        width: placeholderW,
        height: placeholderH,
        margin: const EdgeInsets.symmetric(vertical: 4),
        decoration: BoxDecoration(
          color: palette.soft,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: palette.border),
        ),
        alignment: Alignment.center,
        child: Icon(Icons.image_outlined, size: 16, color: palette.muted),
      );
    }

    if (alt.isNotEmpty &&
        alt != '[Remote image blocked]' &&
        alt != '[Image failed to load]') {
      return Text(alt, style: TextStyle(color: palette.muted, fontSize: 12));
    }
    return const SizedBox.shrink();
  }

  Future<void> _allowSenderImages(String senderEmail) async {
    final normalized = senderEmail.trim().toLowerCase();
    if (normalized.isEmpty) return;
    final updated = Set<String>.from(_imageAllowList)..add(normalized);
    setState(() {
      _imageAllowList = updated;
      _hydratedImagesKey = null;
      _hydratedHtml = null;
    });
    await ref
        .read(mailRepositoryProvider)
        .setSetting('remote_image_allowlist', jsonEncode(updated.toList()));
  }

  String _safeAttachmentFilename(String rawName, String mimeType) {
    final cleaned = rawName
        .replaceAll(RegExp(r'[<>:"/\\|?*\x00-\x1F]'), '_')
        .trim()
        .replaceAll(RegExp(r'^\.+|\.+$'), '');
    final base = cleaned.isEmpty ? 'attachment' : cleaned;
    final dot = base.lastIndexOf('.');
    final hasExt = dot > 0 && base.length - dot - 1 <= 8;
    if (hasExt) return base;
    final ext = switch (mimeType.trim().toLowerCase()) {
      'image/jpeg' || 'image/jpg' => 'jpg',
      'image/png' => 'png',
      'image/gif' => 'gif',
      'image/webp' => 'webp',
      'application/pdf' => 'pdf',
      'application/zip' => 'zip',
      'text/calendar' => 'ics',
      'text/plain' => 'txt',
      _ => null,
    };
    return ext != null ? '$base.$ext' : base;
  }

  Future<String> _uniqueDestPath(String destDir, String fileName) async {
    var candidate = '$destDir${Platform.pathSeparator}$fileName';
    if (!await File(candidate).exists()) return candidate;
    final dot = fileName.lastIndexOf('.');
    final stem = dot > 0 ? fileName.substring(0, dot) : fileName;
    final ext = dot > 0 ? fileName.substring(dot) : '';
    for (var i = 1; i < 1000; i++) {
      candidate = '$destDir${Platform.pathSeparator}$stem ($i)$ext';
      if (!await File(candidate).exists()) return candidate;
    }
    return candidate;
  }

  Future<String?> _writeAttachmentOriginalToDir(
    EmailAttachment att,
    String destDir,
  ) async {
    final safeName = _safeAttachmentFilename(att.fileName, att.mimeType);
    final destPath = await _uniqueDestPath(destDir, safeName);
    final srcPath = att.localPath;

    if (srcPath != null && srcPath.isNotEmpty && await File(srcPath).exists()) {
      final srcFile = File(srcPath);
      final srcLen = await srcFile.length();
      if (srcLen == 0) {
        throw StateError('Attachment "${att.fileName}" is empty on disk.');
      }
      await srcFile.copy(destPath);
      final outLen = await File(destPath).length();
      if (outLen != srcLen) {
        await File(destPath).delete().catchError((_) => File(destPath));
        throw StateError(
          'Integrity mismatch saving "${att.fileName}" (expected $srcLen bytes, wrote $outLen bytes).',
        );
      }
      return destPath;
    }

    // Fallback to encrypted .cst blob store when loose file path is missing.
    final blob = await NativeMailService.instance.readCstAttachment(att.id);
    final b64 = blob['data_base64'] as String? ?? '';
    final bytes = base64Decode(b64);
    if (bytes.isEmpty) {
      throw StateError('Attachment "${att.fileName}" contains no bytes.');
    }
    final resolvedMime = (blob['content_type'] as String?) ?? att.mimeType;
    final finalPath = destPath ==
            '$destDir${Platform.pathSeparator}$safeName'
        ? await _uniqueDestPath(
            destDir,
            _safeAttachmentFilename(att.fileName, resolvedMime),
          )
        : destPath;
    final outFile = File(finalPath);
    await outFile.writeAsBytes(bytes, flush: true);
    final outLen = await outFile.length();
    if (outLen != bytes.length) {
      await outFile.delete().catchError((_) => outFile);
      throw StateError(
        'Integrity mismatch saving "${att.fileName}" (expected ${bytes.length} bytes, wrote $outLen bytes).',
      );
    }
    return finalPath;
  }

  Future<void> _saveAttachmentAs(EmailAttachment att) async {
    try {
      final pickedDir = await NativeMailService.instance.pickLocalDirectory();
      final destDir = (pickedDir != null && pickedDir.trim().isNotEmpty)
          ? pickedDir.trim()
          : '${Platform.environment['USERPROFILE'] ?? Directory.current.path}${Platform.pathSeparator}Downloads';
      await Directory(destDir).create(recursive: true);
      final savedPath = await _writeAttachmentOriginalToDir(att, destDir);
      if (mounted && savedPath != null) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Saved original to $savedPath')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not save "${att.fileName}": $e')),
        );
      }
    }
  }

  Future<void> _saveAllAttachments(List<EmailAttachment> atts) async {
    final pickedDir = await NativeMailService.instance.pickLocalDirectory();
    final storageRoot = NativeMailService.instance.storageRoot;
    final baseDir = (pickedDir != null && pickedDir.trim().isNotEmpty)
        ? pickedDir.trim()
        : ((storageRoot != null && storageRoot.trim().isNotEmpty)
              ? '$storageRoot${Platform.pathSeparator}Downloads${Platform.pathSeparator}Attachments'
              : '${Platform.environment['USERPROFILE'] ?? Directory.current.path}${Platform.pathSeparator}Downloads${Platform.pathSeparator}CelestialAttachments');
    await Directory(baseDir).create(recursive: true);
    int saved = 0;
    int failed = 0;
    for (final att in atts) {
      try {
        final path = await _writeAttachmentOriginalToDir(att, baseDir);
        if (path != null) saved++;
      } catch (_) {
        failed++;
      }
    }
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            failed == 0
                ? 'Saved $saved attachment(s) to $baseDir'
                : 'Saved $saved attachment(s) to $baseDir ($failed failed)',
          ),
        ),
      );
    }
  }

  Future<void> _copyAttachmentToClipboard(EmailAttachment att) async {
    final p = att.localPath;
    if (p == null || p.isEmpty || !await File(p).exists()) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Attachment "${att.fileName}" is not downloaded yet.',
            ),
          ),
        );
      }
      return;
    }
    await Pasteboard.writeFiles([p]);
    if (mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Copied "${att.fileName}" to clipboard')),
      );
    }
  }

  @override
  void dispose() {
    _replyController.dispose();
    super.dispose();
  }

  Future<void> _sendInlineReply(
    EmailMessage msg,
    EmailAccount sendingAccount,
  ) async {
    if (_isSendingReply) return;
    final replyBody = _replyController.text.trim();
    if (replyBody.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Please enter a reply message before sending.'),
        ),
      );
      return;
    }

    if (!sendingAccount.isValid) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('No connected sending account available.'),
        ),
      );
      return;
    }

    final replySubject = msg.subject.toLowerCase().startsWith('re:')
        ? msg.subject
        : 'Re: ${msg.subject}';

    final toList = <String>[
      if (msg.senderAddress.isNotEmpty) msg.senderAddress,
    ];
    if (toList.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Cannot reply: sender email address is missing.'),
        ),
      );
      return;
    }

    final ccList = _isReplyAll
        ? [
            ...msg.toRecipients.where(
              (a) =>
                  a.toLowerCase() !=
                      sendingAccount.emailAddress.toLowerCase() &&
                  a.toLowerCase() != msg.senderAddress.toLowerCase(),
            ),
            ...msg.ccRecipients.where(
              (a) =>
                  a.toLowerCase() != sendingAccount.emailAddress.toLowerCase(),
            ),
          ]
        : const <String>[];

    setState(() => _isSendingReply = true);
    final undoSeconds = ref.read(mailProvider).undoSendSeconds;
    if (undoSeconds > 0) {
      final messenger = ScaffoldMessenger.of(context);
      messenger.hideCurrentSnackBar();
      messenger.showSnackBar(
        SnackBar(
          content: Text('Sending reply in $undoSeconds seconds…'),
          duration: Duration(seconds: undoSeconds),
          action: SnackBarAction(
            label: 'Undo',
            onPressed: () =>
                ref.read(mailProvider.notifier).cancelPendingSend(),
          ),
        ),
      );
    }

    try {
      await ref
          .read(mailProvider.notifier)
          .sendEmail(
            fromAccountId: sendingAccount.id,
            to: toList,
            cc: ccList,
            subject: replySubject,
            bodyText:
                '$replyBody\n\nOn ${DateFormat('EEE, MMM d, y h:mm a').format(msg.timestamp)}, ${msg.senderName} <${msg.senderAddress}> wrote:\n> ${msg.bodyText.replaceAll('\n', '\n> ')}',
            closeComposeOnSuccess: false,
            honorUndoSendDelay: true,
          );

      if (mounted) {
        setState(() {
          _isInlineReplyOpen = false;
          _isReplyAll = false;
          _isSendingReply = false;
        });
        _replyController.clear();
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Reply sent via SMTP and saved to Sent folder.'),
            backgroundColor: Color(0xFF1E3A8A),
            duration: Duration(seconds: 3),
          ),
        );
      }
    } on SendCancelledException {
      if (mounted) {
        setState(() => _isSendingReply = false);
        ScaffoldMessenger.of(context).hideCurrentSnackBar();
      }
    } catch (e) {
      if (mounted) {
        setState(() => _isSendingReply = false);
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'Failed to send reply: ${e.toString().replaceFirst('Exception: ', '')}\nYour reply draft has been preserved.',
            ),
            backgroundColor: const Color(0xFF991B1B),
            duration: const Duration(seconds: 6),
          ),
        );
      }
    }
  }

  Future<void> _convertEmailToTask(EmailMessage msg) async {
    try {
      await NativeMailService.instance.saveTask({
        'list_name': 'Email Follow-ups',
        'title': msg.subject,
        'notes': 'From: ${msg.senderName} <${msg.senderAddress}>\n\n${msg.snippet}',
        'due_date': DateTime.now().add(const Duration(days: 1)).millisecondsSinceEpoch,
        'priority': msg.isImportant ? 'High' : 'Medium',
        'reminder': 'None',
        'is_completed': false,
        'subtasks_json': '[]',
      });
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Created Task linked to this email.')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Failed to create task: $e')),
        );
      }
    }
  }

  Future<void> _createEventFromEmail(EmailMessage msg) async {
    try {
      final icsAtt = msg.attachments.where((a) {
        final lower = a.fileName.toLowerCase();
        return lower.endsWith('.ics') || a.mimeType.contains('calendar');
      }).firstOrNull;
      ParsedIcsEvent parsed;
      if (icsAtt?.localPath != null && await File(icsAtt!.localPath!).exists()) {
        final raw = await File(icsAtt.localPath!).readAsString();
        final list = IcsHelper.parseIcs(raw);
        parsed = list.isNotEmpty
            ? list.first
            : IcsHelper.extractMeetingFromEmail(msg);
      } else {
        parsed = IcsHelper.extractMeetingFromEmail(msg);
      }
      await NativeMailService.instance.saveEvent(
        CalendarEvent(
          id: 'evt_${DateTime.now().millisecondsSinceEpoch}',
          calendarId: 'cal_default_work',
          title: parsed.title,
          description: parsed.description,
          location: parsed.location,
          startTime: parsed.startTime,
          endTime: parsed.endTime,
          isAllDay: parsed.isAllDay,
          color: const Color(0xFF38BDF8),
        ),
      );
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Added "${parsed.title}" to Calendar.')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not create event: $e')),
        );
      }
    }
  }

  Future<void> _showMessageHeadersDialog(EmailMessage msg) async {
    final palette = CelestialThemePalette.of(context);
    Map<String, dynamic> info = {};
    try {
      info = await ref.read(mailRepositoryProvider).getMessageHeaders(msg.id);
    } catch (_) {}
    if (!mounted) return;
    await showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: palette.content,
        title: const Text('Headers & MIME Inspection'),
        content: SizedBox(
          width: 640,
          height: 420,
          child: SingleChildScrollView(
            child: SelectableText(
              'Message ID: ${info['message_id'] ?? msg.id}\n'
              'Category: ${info['category'] ?? msg.category}\n'
              'Spam Status: ${info['spam_status'] ?? msg.spamStatus}\n'
              'List-ID: ${info['list_id'] ?? 'None'}\n'
              'Attachments: ${msg.attachments.map((a) => '${a.fileName} (${a.mimeType}, ${a.formattedSize})').join(', ')}\n\n'
              '--- RAW HEADERS ---\n${info['raw_headers'] ?? ''}\n\n'
              '--- RAW HTML ---\n${msg.bodyHtml ?? '(Plain text only)'}',
              style: TextStyle(
                fontFamily: 'Consolas',
                fontSize: 12,
                color: palette.textSecondary,
              ),
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Future<void> _showSecurityCheckDialog(EmailMessage msg) async {
    final palette = CelestialThemePalette.of(context);
    final repo = ref.read(mailRepositoryProvider);
    final sec = await repo.analyzeMessageSecurity(msg.id);
    if (!mounted) return;
    await showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        backgroundColor: palette.content,
        title: const Text('Security Check'),
        content: SizedBox(
          width: 520,
          child: SingleChildScrollView(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'Security Assessment: ${(sec['risk_level'] ?? 'safe').toString().toUpperCase()}',
                  style: TextStyle(
                    color: (sec['risk_level'] == 'high')
                        ? Colors.redAccent
                        : palette.text,
                    fontWeight: FontWeight.w700,
                    fontSize: 12.5,
                  ),
                ),
                const SizedBox(height: 6),
                ...((sec['summary_warnings'] as List<dynamic>? ?? const []).map(
                  (w) => Text(
                    '⚠ $w',
                    style: TextStyle(
                      color: palette.textSecondary,
                      fontSize: 12,
                    ),
                  ),
                )),
                if ((sec['summary_warnings'] as List<dynamic>? ?? const [])
                    .isEmpty)
                  Text(
                    'No suspicious links, spoofing indicators, or unsafe attachments detected.',
                    style: TextStyle(color: palette.muted, fontSize: 12),
                  ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  void _openDraftInCompose(EmailMessage msg) {
    ref
        .read(mailProvider.notifier)
        .openCompose(
          prefill: ComposeDraftPrefill(
            draftId: msg.id,
            accountId: msg.accountId,
            to: msg.toRecipients.join(', '),
            cc: msg.ccRecipients.join(', '),
            subject: msg.subject == '(No subject)' ? '' : msg.subject,
            bodyText: msg.bodyText,
          ),
        );
  }

  void _openForwardCompose(EmailMessage msg, String dateStr, String timeStr) {
    ref
        .read(mailProvider.notifier)
        .openCompose(
          prefill: ComposeDraftPrefill(
            accountId: msg.accountId,
            subject: msg.subject.toLowerCase().startsWith('fwd:')
                ? msg.subject
                : 'Fwd: ${msg.subject}',
            bodyText:
                '\n\n---------- Forwarded message ---------\n'
                'From: ${msg.senderName} <${msg.senderAddress}>\n'
                'Date: $dateStr $timeStr\n'
                'Subject: ${msg.subject}\n\n'
                '${msg.bodyText}',
          ),
        );
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final themeSettings = ref.watch(themeSettingsProvider);
    final paneColor = themeSettings.panelColor(
      palette,
      palette.content,
      showWallpaperInArea: themeSettings.showInReadingPane,
    );
    final mailState = ref.watch(mailProvider);
    ref.listen<bool>(mailProvider.select((s) => s.blockRemoteImages), (
      prev,
      next,
    ) {
      if (prev != next) {
        _loadImagePolicySettings();
      }
    });
    final msg = mailState.selectedMessage;

    if (mailState.accounts.isEmpty) {
      return Container(
        color: paneColor,
        child: CelestialStateView(
          icon: Icons.mail_lock_outlined,
          title: 'Welcome to CELESTIAL Mail',
          subtitle:
              'Connect a real IMAP, POP3, or SMTP account to start syncing and sending email.',
          actionLabel: 'Add Account',
          actionIcon: Icons.add_rounded,
          onAction: () {
            showDialog(
              context: context,
              barrierColor: Colors.black.withValues(alpha: 0.65),
              builder: (ctx) => const AccountSetupDialog(),
            );
          },
        ),
      );
    }

    if (msg == null) {
      return Container(
        color: paneColor,
        child: const CelestialStateView(
          icon: Icons.mark_email_read_outlined,
          title: 'No message selected',
          subtitle: 'Choose a message from the list to preview it.',
        ),
      );
    }

    final msgAccount = mailState.accounts.firstWhere(
      (a) => a.id == msg.accountId,
      orElse: () => mailState.activeAccount,
    );
    final dateStr = DateFormat('EEE, MMM d, y').format(msg.timestamp);
    final timeStr = DateFormat('h:mm a').format(msg.timestamp);
    final isFocusedMode = mailState.isFocusedReadingOpen;

    return Container(
      color: paneColor,
      child: Column(
        children: [
          // 1. Reading View Action Toolbar (Back to inbox, Archive, Delete, Star, Label, Reply, Forward, More)
          CelestialActionToolbar(
            leading: [
              CelestialToolbarButton(
                icon: Icons.arrow_back_rounded,
                label: 'Back to inbox',
                tooltip: isFocusedMode
                    ? 'Return to Inbox list'
                    : 'Focus Inbox list',
                onTap: () {
                  ref.read(navigationProvider.notifier).setSection(NavSection.mail);
                  if (isFocusedMode) {
                    ref.read(mailProvider.notifier).closeFocusedReading();
                  } else {
                    ref.read(mailProvider.notifier).selectMessage(null);
                  }
                },
              ),
              Container(
                width: 1,
                height: 18,
                margin: const EdgeInsets.symmetric(horizontal: 6),
                color: palette.border,
              ),
              CelestialToolbarButton(
                icon: Icons.archive_outlined,
                label: 'Archive',
                tooltip: 'Archive message',
                onTap: () =>
                    ref.read(mailProvider.notifier).archiveMessage(msg.id),
              ),
              const SizedBox(width: 2),
              CelestialToolbarButton(
                icon: Icons.delete_outline_rounded,
                label: 'Delete',
                tooltip: 'Delete message',
                onTap: () =>
                    ref.read(mailProvider.notifier).deleteMessage(msg.id),
              ),
              const SizedBox(width: 2),
              CelestialToolbarButton(
                icon: msg.isStarred
                    ? Icons.star_rounded
                    : Icons.star_border_rounded,
                iconColor: msg.isStarred ? const Color(0xFFFBBF24) : null,
                tooltip: msg.isStarred ? 'Remove star' : 'Star message',
                onTap: () =>
                    ref.read(mailProvider.notifier).toggleStar(msg.id),
              ),
              const SizedBox(width: 2),
              PopupMenuButton<String>(
                tooltip: 'Apply label / tag',
                color: palette.content,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(10),
                  side: BorderSide(color: palette.border),
                ),
                onSelected: (tagId) =>
                    ref.read(mailProvider.notifier).toggleTag(msg.id, tagId),
                itemBuilder: (context) {
                  if (mailState.tags.isEmpty) {
                    return [
                      PopupMenuItem<String>(
                        enabled: false,
                        child: Text(
                          'No tags created yet',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ),
                    ];
                  }
                  return mailState.tags.map((t) {
                    final hasTag = msg.tagIds.contains(t.id);
                    return PopupMenuItem<String>(
                      value: t.id,
                      child: Row(
                        children: [
                          Container(
                            width: 8,
                            height: 8,
                            decoration: BoxDecoration(
                              color: t.color,
                              shape: BoxShape.circle,
                            ),
                          ),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Text(
                              t.name,
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 12.5,
                              ),
                            ),
                          ),
                          if (hasTag)
                            Icon(
                              Icons.check_rounded,
                              size: 15,
                              color: palette.accent,
                            ),
                        ],
                      ),
                    );
                  }).toList();
                },
                child: Container(
                  height: 30,
                  padding: const EdgeInsets.symmetric(horizontal: 9),
                  decoration: BoxDecoration(
                    borderRadius: BorderRadius.circular(7),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        Icons.label_outline_rounded,
                        size: 15.5,
                        color: palette.muted,
                      ),
                      const SizedBox(width: 5),
                      Text(
                        'Label',
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 12,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              CelestialToolbarButton(
                icon: Icons.mark_email_unread_outlined,
                tooltip: 'Mark as unread',
                onTap: () =>
                    ref.read(mailProvider.notifier).markAsRead(msg.id, false),
              ),
            ],
            trailing: [
              if (msg.isDraft ||
                  msg.folderId.toLowerCase().contains('draft')) ...[
                CelestialToolbarButton(
                  icon: Icons.edit_outlined,
                  label: 'Edit draft',
                  onTap: () => _openDraftInCompose(msg),
                ),
                const SizedBox(width: 4),
              ],
              CelestialToolbarButton(
                icon: mailState.defaultReplyBehavior == 'Reply all'
                    ? Icons.reply_all_rounded
                    : Icons.reply_rounded,
                label: mailState.defaultReplyBehavior == 'Reply all'
                    ? 'Reply all'
                    : 'Reply',
                isPrimary: true,
                onTap: () {
                  setState(() {
                    _isReplyAll =
                        mailState.defaultReplyBehavior == 'Reply all';
                    _isInlineReplyOpen = true;
                  });
                },
              ),
              const SizedBox(width: 4),
              CelestialToolbarButton(
                icon: Icons.forward_rounded,
                label: 'Forward',
                onTap: () => _openForwardCompose(msg, dateStr, timeStr),
              ),
              const SizedBox(width: 2),
              if (mailState.isReadingPaneVisible &&
                  mailState.readingPaneLayout != 'Hidden')
                CelestialToolbarButton(
                  icon: isFocusedMode
                      ? Icons.close_fullscreen_rounded
                      : Icons.open_in_full_rounded,
                  tooltip: isFocusedMode
                      ? 'Exit full reading view'
                      : 'Open dedicated reading view',
                  onTap: () {
                    if (isFocusedMode) {
                      ref.read(mailProvider.notifier).closeFocusedReading();
                    } else {
                      ref.read(mailProvider.notifier).openFocusedReading(msg);
                    }
                  },
                ),
              PopupMenuButton<String>(
                tooltip: 'More actions',
                color: palette.content,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(10),
                  side: BorderSide(color: palette.border),
                ),
                onSelected: (action) {
                  final notifier = ref.read(mailProvider.notifier);
                  switch (action) {
                    case 'mark_unread':
                      notifier.markAsRead(msg.id, false);
                      break;
                    case 'toggle_pin':
                      notifier.toggleMessagePinned(msg.id);
                      break;
                    case 'snooze_1h':
                      notifier.snoozeMessage(
                        msg.id,
                        DateTime.now().add(const Duration(hours: 1)),
                      );
                      break;
                    case 'snooze_tomorrow':
                      final tomorrow = DateTime.now().add(
                        const Duration(days: 1),
                      );
                      notifier.snoozeMessage(
                        msg.id,
                        DateTime(
                          tomorrow.year,
                          tomorrow.month,
                          tomorrow.day,
                          9,
                          0,
                        ),
                      );
                      break;
                    case 'unsnooze':
                      notifier.snoozeMessage(msg.id, null);
                      break;
                    case 'create_task':
                      _convertEmailToTask(msg);
                      break;
                    case 'create_event':
                      _createEventFromEmail(msg);
                      break;
                    case 'security_check':
                      _showSecurityCheckDialog(msg);
                      break;
                    case 'view_headers':
                      _showMessageHeadersDialog(msg);
                      break;
                    case 'filter_like_this':
                      showDialog<void>(
                        context: context,
                        barrierColor: Colors.black.withValues(alpha: 0.45),
                        builder: (_) => RulesDialog(
                          initialSender: msg.senderAddress,
                          initialSubject: msg.subject,
                          initialAccountId: msg.accountId,
                          initialFolderId: msg.folderId,
                          initialCategory: msg.category,
                        ),
                      );
                      break;
                    case 'toggle_important':
                      notifier.toggleImportant(msg.id);
                      break;
                    case 'move_spam':
                      notifier.moveMessage(msg.id, 'uf_spam');
                      break;
                  }
                },
                itemBuilder: (context) => [
                  PopupMenuItem<String>(
                    value: 'mark_unread',
                    child: Text(
                      'Mark as unread',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'toggle_pin',
                    child: Text(
                      msg.isPinned ? 'Unpin message' : 'Pin to top',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: msg.isSnoozed ? 'unsnooze' : 'snooze_tomorrow',
                    child: Text(
                      msg.isSnoozed
                          ? 'Unsnooze'
                          : 'Snooze until tomorrow 9 AM',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'create_task',
                    child: Text(
                      'Convert to Task',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'create_event',
                    child: Text(
                      'Create Calendar Event',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'security_check',
                    child: Text(
                      'Security Check',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'view_headers',
                    child: Text(
                      'Inspect Headers & MIME',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'filter_like_this',
                    child: Text(
                      'Filter messages like this',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'toggle_important',
                    child: Text(
                      msg.isImportant
                          ? 'Remove important'
                          : 'Mark as important',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                  PopupMenuItem<String>(
                    value: 'move_spam',
                    child: Text(
                      'Report spam',
                      style: TextStyle(color: palette.text, fontSize: 12.5),
                    ),
                  ),
                ],
                child: Container(
                  width: 30,
                  height: 30,
                  alignment: Alignment.center,
                  child: Icon(
                    Icons.more_horiz_rounded,
                    size: 18,
                    color: palette.muted,
                  ),
                ),
              ),
            ],
          ),

          // 2. Scrollable Email Reading Surface (clipped & width-bounded)
          Expanded(
            child: ClipRect(
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(24, 18, 24, 28),
                child: Align(
                  alignment: Alignment.topCenter,
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 920),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        // Message Header Card
                        MessageHeaderCard(
                          message: msg,
                          account: msgAccount,
                          allTags: mailState.tags,
                          availableCategories: mailState.availableCategories,
                          dateStr: dateStr,
                          timeStr: timeStr,
                          isRecipientDetailsExpanded:
                              _isRecipientDetailsExpanded,
                          onToggleRecipientDetails: () => setState(
                            () => _isRecipientDetailsExpanded =
                                !_isRecipientDetailsExpanded,
                          ),
                          onSelectCategory: (cat) {
                            ref
                                .read(mailProvider.notifier)
                                .setMessageCategory(msg.id, cat);
                          },
                          onCreateCustomCategory: () async {
                            final created = await _promptCustomCategoryDialog(
                              context,
                              palette,
                            );
                            if (created != null && created.isNotEmpty) {
                              await ref
                                  .read(mailProvider.notifier)
                                  .setMessageCategory(msg.id, created);
                            }
                          },
                        ),

                        if ((msg.hasExternalImages ||
                                HtmlSanitizer.hasRemoteImages(
                                  msg.bodyHtml ?? '',
                                )) &&
                            _imagePolicy != 'always' &&
                            !_imageAllowList.contains(
                              msg.senderAddress.trim().toLowerCase(),
                            ) &&
                            mailState.blockRemoteImages) ...[
                          const SizedBox(height: 14),
                          // Privacy & Security Banner
                          Container(
                            width: double.infinity,
                            padding: const EdgeInsets.symmetric(
                              horizontal: 14,
                              vertical: 10,
                            ),
                            decoration: BoxDecoration(
                              color: palette.banner,
                              borderRadius: BorderRadius.circular(10),
                              border: Border.all(
                                color: palette.bannerBorder,
                                width: 1.0,
                              ),
                            ),
                            child: Wrap(
                              spacing: 10,
                              runSpacing: 6,
                              crossAxisAlignment: WrapCrossAlignment.center,
                              children: [
                                Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Icon(
                                      Icons.verified_user_outlined,
                                      size: 16,
                                      color: palette.accent,
                                    ),
                                    const SizedBox(width: 10),
                                    Flexible(
                                      child: Text(
                                        mailState.loadExternalImages
                                            ? 'Remote images allowed for this message.'
                                            : 'Remote images are blocked to protect your privacy.',
                                        style: TextStyle(
                                          color: palette.text,
                                          fontSize: 12.5,
                                          fontWeight: FontWeight.w500,
                                        ),
                                      ),
                                    ),
                                  ],
                                ),
                                if (!mailState.loadExternalImages &&
                                    _imagePolicy != 'never')
                                  Wrap(
                                    spacing: 4,
                                    runSpacing: 4,
                                    children: [
                                      TextButton(
                                        onPressed: () => ref
                                            .read(mailProvider.notifier)
                                            .toggleExternalImages(),
                                        child: const Text(
                                          'Download images',
                                          style: TextStyle(
                                            fontSize: 12,
                                            fontWeight: FontWeight.w600,
                                          ),
                                        ),
                                      ),
                                      if (msg.senderAddress.trim().isNotEmpty)
                                        TextButton(
                                          onPressed: () => _allowSenderImages(
                                            msg.senderAddress,
                                          ),
                                          child: const Text(
                                            'Always allow sender',
                                            style: TextStyle(fontSize: 12),
                                          ),
                                        ),
                                    ],
                                  ),
                              ],
                            ),
                          ),
                        ],

                        const SizedBox(height: 16),

                        // Clearly Defined Email Body Content Container
                        Container(
                          width: double.infinity,
                          clipBehavior: Clip.antiAlias,
                          padding: const EdgeInsets.all(20),
                          decoration: BoxDecoration(
                            color: palette.content,
                            borderRadius: BorderRadius.circular(12),
                            border: Border.all(
                              color: palette.border,
                              width: 1.0,
                            ),
                          ),
                          child: GestureDetector(
                            onSecondaryTapDown: (details) async {
                              final action = await showMenu<String>(
                                context: context,
                                position: RelativeRect.fromLTRB(
                                  details.globalPosition.dx,
                                  details.globalPosition.dy,
                                  details.globalPosition.dx,
                                  details.globalPosition.dy,
                                ),
                                items: const [
                                  PopupMenuItem(
                                    value: 'copy',
                                    child: Text('Copy message text'),
                                  ),
                                  PopupMenuItem(
                                    value: 'reply',
                                    child: Text('Reply with quote'),
                                  ),
                                ],
                              );
                              if (action == 'copy') {
                                await Clipboard.setData(
                                  ClipboardData(text: msg.bodyText),
                                );
                              } else if (action == 'reply') {
                                setState(() {
                                  _isInlineReplyOpen = true;
                                  _isReplyAll = false;
                                });
                              }
                            },
                            child: LayoutBuilder(
                              builder: (context, bodyConstraints) {
                                final maxContentWidth =
                                    bodyConstraints.maxWidth.isFinite
                                    ? bodyConstraints.maxWidth
                                    : 640.0;
                                return _buildMessageBody(
                                  msg: msg,
                                  mailState: mailState,
                                  palette: palette,
                                  maxContentWidth: maxContentWidth,
                                );
                              },
                            ),
                          ),
                        ),

                        const SizedBox(height: 22),

                        // Attachments Section
                        if (msg.attachments.isNotEmpty) ...[
                          Container(
                            width: double.infinity,
                            padding: const EdgeInsets.all(16),
                            decoration: BoxDecoration(
                              color: palette.soft.withValues(alpha: 0.35),
                              borderRadius: BorderRadius.circular(12),
                              border: Border.all(color: palette.border),
                            ),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(
                                  children: [
                                    Icon(
                                      Icons.attach_file_rounded,
                                      size: 15,
                                      color: palette.muted,
                                    ),
                                    const SizedBox(width: 6),
                                    Expanded(
                                      child: Text(
                                        '${msg.attachments.length} attachments · ${_formatTotalSize(msg.attachments)}',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: TextStyle(
                                          color: palette.textSecondary,
                                          fontSize: 12,
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                    ),
                                    TextButton.icon(
                                      onPressed: () =>
                                          _saveAllAttachments(msg.attachments),
                                      icon: const Icon(
                                        Icons.download_rounded,
                                        size: 15,
                                      ),
                                      label: const Text(
                                        'Save all',
                                        style: TextStyle(fontSize: 12),
                                      ),
                                    ),
                                  ],
                                ),
                                const SizedBox(height: 10),
                                Wrap(
                                  spacing: 12,
                                  runSpacing: 10,
                                  children: msg.attachments.map((att) {
                                    return CelestialAttachmentCard(
                                      attachment: att,
                                      onSaveAs: () => _saveAttachmentAs(att),
                                      onCopyFile: () =>
                                          _copyAttachmentToClipboard(att),
                                    );
                                  }).toList(),
                                ),
                              ],
                            ),
                          ),
                          const SizedBox(height: 22),
                        ],

                        // Inline Reply Composer or Quick Action Bar
                        if (_isInlineReplyOpen) ...[
                          _InlineReplyComposer(
                            senderLabel:
                                '${msgAccount.displayName} · ${msgAccount.emailAddress}',
                            recipientName: msg.senderName,
                            recipientEmail: msg.senderAddress,
                            controller: _replyController,
                            isSending: _isSendingReply,
                            onSend: () => _sendInlineReply(msg, msgAccount),
                            onDiscard: () {
                              setState(() {
                                _isInlineReplyOpen = false;
                                _isReplyAll = false;
                              });
                              _replyController.clear();
                            },
                          ),
                        ] else if (msg.isDraft ||
                            msg.folderId.toLowerCase().contains('draft')) ...[
                          Row(
                            children: [
                              _QuickReplyButton(
                                icon: Icons.edit_outlined,
                                label: 'Continue editing draft',
                                onTap: () => _openDraftInCompose(msg),
                              ),
                            ],
                          ),
                        ] else ...[
                          Wrap(
                            spacing: 10,
                            runSpacing: 8,
                            children: [
                              _QuickReplyButton(
                                icon: Icons.reply_rounded,
                                label: 'Reply',
                                onTap: () {
                                  setState(() {
                                    _isReplyAll = false;
                                    _isInlineReplyOpen = true;
                                  });
                                },
                              ),
                              _QuickReplyButton(
                                icon: Icons.reply_all_rounded,
                                label: 'Reply all',
                                onTap: () {
                                  setState(() {
                                    _isReplyAll = true;
                                    _isInlineReplyOpen = true;
                                  });
                                },
                              ),
                              _QuickReplyButton(
                                icon: Icons.forward_rounded,
                                label: 'Forward',
                                onTap: () =>
                                    _openForwardCompose(msg, dateStr, timeStr),
                              ),
                            ],
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildMessageBody({
    required EmailMessage msg,
    required MailState mailState,
    required CelestialThemePalette palette,
    required double maxContentWidth,
  }) {
    final hasRawHtml = msg.bodyHtml != null && msg.bodyHtml!.trim().isNotEmpty;
    final hasPlainText = msg.bodyText.trim().isNotEmpty;

    if (mailState.loadingMessageBodyId == msg.id && !hasRawHtml && !hasPlainText) {
      return Container(
        width: double.infinity,
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
        decoration: BoxDecoration(
          color: palette.soft.withValues(alpha: 0.55),
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: palette.border),
        ),
        child: Row(
          children: [
            SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(
                strokeWidth: 2,
                color: palette.accent,
              ),
            ),
            const SizedBox(width: 12),
            Text(
              'Loading message content…',
              style: TextStyle(color: palette.textSecondary, fontSize: 13),
            ),
          ],
        ),
      );
    }

    if (mailState.messageBodyError != null && !hasRawHtml && !hasPlainText) {
      return Container(
        width: double.infinity,
        padding: const EdgeInsets.all(16),
        decoration: BoxDecoration(
          color: palette.soft.withValues(alpha: 0.7),
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: palette.danger.withValues(alpha: 0.4)),
        ),
        child: Row(
          children: [
            Icon(Icons.error_outline_rounded, size: 18, color: palette.danger),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                'Failed to load message body: ${mailState.messageBodyError}',
                style: TextStyle(color: palette.textSecondary, fontSize: 13),
              ),
            ),
            const SizedBox(width: 12),
            TextButton(
              onPressed: () => ref
                  .read(mailProvider.notifier)
                  .retryFetchMessageBody(msg.id),
              child: const Text('Retry'),
            ),
          ],
        ),
      );
    }

    if (!hasRawHtml) {
      if (!hasPlainText) {
        return Text(
          'This message has no content.',
          style: TextStyle(
            color: palette.muted,
            fontSize: 13.5,
            fontStyle: FontStyle.italic,
          ),
        );
      }
      return SizedBox(
        width: maxContentWidth,
        child: _PlainTextEmailView(
          text: msg.bodyText,
          palette: palette,
          onLinkTap: _openExternalLink,
        ),
      );
    }

    if (_lastRenderedMessageId != msg.id) {
      _lastRenderedMessageId = msg.id;
      _hydratedImagesKey = null;
      _hydratedHtml = null;
      _isLoadingRemoteImages = false;
      _failedImageUrls = const [];
      _sanitizedCacheKey = null;
      _sanitizedCacheHtml = null;
      _suspiciousLinks = const [];
      _isRecipientDetailsExpanded = false;
    }

    final rawHtml = msg.bodyHtml!;
    final hasRemoteImg =
        msg.hasExternalImages || HtmlSanitizer.hasRemoteImages(rawHtml);
    final blockRemote =
        hasRemoteImg &&
        _imagePolicy != 'always' &&
        !_imageAllowList.contains(msg.senderAddress.trim().toLowerCase()) &&
        mailState.blockRemoteImages &&
        !mailState.loadExternalImages;

    final sCacheKey =
        '${msg.id}|$blockRemote|${mailState.blockTracking}|${palette.isDark}|${msg.inlineCids.length}|${msg.attachments.length}|${rawHtml.length}';
    String sanitized;
    try {
      if (_sanitizedCacheKey == sCacheKey && _sanitizedCacheHtml != null) {
        sanitized = _sanitizedCacheHtml!;
      } else {
        final detailed = HtmlSanitizer.sanitizeDetailed(
          rawHtml,
          blockRemoteImages: blockRemote,
          blockTracking: mailState.blockTracking,
          inlineCids: msg.inlineCids,
          attachments: msg.attachments,
          adaptDarkTheme: palette.isDark,
        );
        sanitized = detailed.html;
        _sanitizedCacheKey = sCacheKey;
        _sanitizedCacheHtml = sanitized;
        _suspiciousLinks = detailed.suspiciousLinks;
      }
    } catch (_) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          _buildHtmlFallbackNotice(palette),
          const SizedBox(height: 10),
          SizedBox(
            width: maxContentWidth,
            child: _PlainTextEmailView(
              text: hasPlainText ? msg.bodyText : 'Unable to display message HTML.',
              palette: palette,
              onLinkTap: _openExternalLink,
            ),
          ),
        ],
      );
    }

    if (!HtmlSanitizer.hasVisibleContent(sanitized) && hasPlainText) {
      return SizedBox(
        width: maxContentWidth,
        child: _PlainTextEmailView(
          text: msg.bodyText,
          palette: palette,
          onLinkTap: _openExternalLink,
        ),
      );
    }

    final hasUnhydratedRemote =
        !blockRemote && HtmlSanitizer.hasRemoteImages(sanitized);
    final key = '${msg.id}:${sanitized.length}:${sanitized.hashCode}';
    if (hasUnhydratedRemote && _hydratedImagesKey != key) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          _ensureRemoteImagesHydrated(msg, sanitized);
        }
      });
    } else if (blockRemote && _hydratedImagesKey != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          setState(() {
            _hydratedImagesKey = null;
            _hydratedHtml = null;
            _isLoadingRemoteImages = false;
            _failedImageUrls = const [];
          });
        }
      });
    }

    final htmlToRender =
        (!blockRemote && _hydratedImagesKey == key && _hydratedHtml != null)
            ? _hydratedHtml!
            : sanitized;

    final htmlStyle = _buildEmailHtmlStyle(palette);
    final extensions = _buildHtmlExtensions(
      palette: palette,
      maxContentWidth: maxContentWidth,
      msg: msg,
      htmlStyle: htmlStyle,
    );

    return SizedBox(
      width: maxContentWidth,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (_isLoadingRemoteImages)
            Padding(
              padding: const EdgeInsets.only(bottom: 10),
              child: Row(
                children: [
                  SizedBox(
                    width: 14,
                    height: 14,
                    child: CircularProgressIndicator(
                      strokeWidth: 2,
                      color: palette.accent,
                    ),
                  ),
                  const SizedBox(width: 8),
                  Text(
                    'Downloading and validating images…',
                    style: TextStyle(color: palette.muted, fontSize: 12),
                  ),
                ],
              ),
            ),
          if (_failedImageUrls.isNotEmpty)
            Container(
              margin: const EdgeInsets.only(bottom: 10),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
              decoration: BoxDecoration(
                color: palette.soft,
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: palette.border),
              ),
              child: Row(
                children: [
                  Icon(
                    Icons.broken_image_outlined,
                    size: 16,
                    color: palette.muted,
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      '${_failedImageUrls.length} image(s) failed download or validation.',
                      style: TextStyle(
                        color: palette.textSecondary,
                        fontSize: 12,
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: () => _ensureRemoteImagesHydrated(
                      msg,
                      sanitized,
                      forceRetry: true,
                    ),
                    child: const Text('Retry'),
                  ),
                ],
              ),
            ),
          SelectionArea(
            child: Html(
              data: htmlToRender,
              onCssParseError: (css, messages) => '',
              onLinkTap: (url, _, _) => _openExternalLink(url),
              extensions: extensions,
              style: htmlStyle,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildHtmlFallbackNotice(CelestialThemePalette palette) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: palette.soft,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: palette.border),
      ),
      child: Row(
        children: [
          Icon(Icons.info_outline_rounded, size: 15, color: palette.muted),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              'Rich HTML layout could not be parsed; showing plain text.',
              style: TextStyle(color: palette.muted, fontSize: 12),
            ),
          ),
        ],
      ),
    );
  }

  Map<String, Style> _buildEmailHtmlStyle(CelestialThemePalette palette) {
    return {
      'html': Style(margin: Margins.zero, padding: HtmlPaddings.zero),
      'body': Style(
        color: palette.textSecondary,
        fontSize: FontSize(14),
        lineHeight: const LineHeight(1.62),
        fontFamily: 'Segoe UI',
        margin: Margins.zero,
        padding: HtmlPaddings.zero,
      ),
      'p': Style(
        margin: Margins.only(top: 0, bottom: 12),
        lineHeight: const LineHeight(1.62),
      ),
      'div': Style(lineHeight: const LineHeight(1.58)),
      'h1': Style(
        fontSize: FontSize(22),
        fontWeight: FontWeight.w700,
        lineHeight: const LineHeight(1.3),
        margin: Margins.only(top: 16, bottom: 8),
      ),
      'h2': Style(
        fontSize: FontSize(18.5),
        fontWeight: FontWeight.w700,
        lineHeight: const LineHeight(1.35),
        margin: Margins.only(top: 14, bottom: 8),
      ),
      'h3': Style(
        fontSize: FontSize(16),
        fontWeight: FontWeight.w600,
        lineHeight: const LineHeight(1.4),
        margin: Margins.only(top: 12, bottom: 6),
      ),
      'h4': Style(
        fontSize: FontSize(14.5),
        fontWeight: FontWeight.w600,
        margin: Margins.only(top: 10, bottom: 4),
      ),
      'blockquote': Style(
        margin: Margins.symmetric(vertical: 10),
        padding: HtmlPaddings.symmetric(horizontal: 14, vertical: 10),
        backgroundColor: palette.soft.withValues(alpha: 0.55),
        border: Border(
          left: BorderSide(
            color: palette.accent.withValues(alpha: 0.55),
            width: 3,
          ),
        ),
      ),
      'ul': Style(
        margin: Margins.only(top: 4, bottom: 12),
        padding: HtmlPaddings.only(left: 24),
      ),
      'ol': Style(
        margin: Margins.only(top: 4, bottom: 12),
        padding: HtmlPaddings.only(left: 24),
      ),
      'li': Style(
        margin: Margins.only(bottom: 4),
        lineHeight: const LineHeight(1.58),
      ),
      'code': Style(
        fontFamily: 'Consolas',
        fontFamilyFallback: const ['Cascadia Code', 'Courier New', 'monospace'],
        fontSize: FontSize(12.5),
        backgroundColor: palette.soft,
        padding: HtmlPaddings.symmetric(horizontal: 4, vertical: 1),
      ),
      'hr': Style(
        margin: Margins.symmetric(vertical: 16),
        height: Height(1),
        border: Border(bottom: BorderSide(color: palette.border, width: 1)),
      ),
    };
  }

  List<HtmlExtension> _buildHtmlExtensions({
    required CelestialThemePalette palette,
    required double maxContentWidth,
    required EmailMessage msg,
    required Map<String, Style> htmlStyle,
  }) {
    final imageExt = TagExtension(
      tagsToExtend: {'img'},
      builder: (extensionContext) => _buildEmailImageWidget(
        extensionContext,
        palette,
        maxContentWidth,
        msg,
      ),
    );
    final preExt = _EmailPreExtension(
      palette: palette,
      maxContentWidth: maxContentWidth,
    );
    final preStylingExt = _CelestialPreStylingExtension(palette: palette);

    late final _EmailTableExtension tableExt;
    tableExt = _EmailTableExtension(
      palette: palette,
      maxContentWidth: maxContentWidth,
      htmlStyle: htmlStyle,
      onLinkTap: _openExternalLink,
      buildCellExtensions: () => [preStylingExt, imageExt, preExt, tableExt],
    );

    return [preStylingExt, imageExt, preExt, tableExt];
  }

  String _formatTotalSize(List<EmailAttachment> atts) {
    int total = 0;
    for (final a in atts) {
      total += a.fileSizeBytes;
    }
    if (total > 1024 * 1024) {
      return '${(total / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(total / 1024).toStringAsFixed(0)} KB';
  }
}

class _QuickReplyButton extends StatefulWidget {
  final IconData icon;
  final String label;
  final VoidCallback onTap;

  const _QuickReplyButton({
    required this.icon,
    required this.label,
    required this.onTap,
  });

  @override
  State<_QuickReplyButton> createState() => _QuickReplyButtonState();
}

class _QuickReplyButtonState extends State<_QuickReplyButton> {
  bool _isHovered = false;

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
          decoration: BoxDecoration(
            color: _isHovered ? palette.hover : Colors.transparent,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border, width: 1.0),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(widget.icon, size: 16, color: palette.muted),
              const SizedBox(width: 8),
              Text(
                widget.label,
                style: TextStyle(
                  color: palette.text,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Interactive Inline Reply Composer matching Page 10 of the design PDF
class _InlineReplyComposer extends StatelessWidget {
  final String senderLabel;
  final String recipientName;
  final String recipientEmail;
  final TextEditingController controller;
  final bool isSending;
  final VoidCallback onSend;
  final VoidCallback onDiscard;

  const _InlineReplyComposer({
    required this.senderLabel,
    required this.recipientName,
    required this.recipientEmail,
    required this.controller,
    this.isSending = false,
    required this.onSend,
    required this.onDiscard,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: palette.content,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: palette.border, width: 1.0),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Header info: From & To
          Text(
            'From $senderLabel',
            style: TextStyle(color: palette.muted, fontSize: 12),
          ),
          const SizedBox(height: 4),
          Text(
            'To $recipientName <$recipientEmail>',
            style: TextStyle(
              color: palette.text,
              fontSize: 13,
              fontWeight: FontWeight.w500,
            ),
          ),
          const SizedBox(height: 12),

          // Message Input Field
          TextField(
            controller: controller,
            maxLines: 6,
            style: TextStyle(color: palette.text, fontSize: 13.5),
            decoration: InputDecoration(
              hintText: 'Write your reply...',
              hintStyle: TextStyle(color: palette.muted, fontSize: 13),
              border: InputBorder.none,
            ),
          ),

          const SizedBox(height: 12),

          // Mini Format Bar: B, I, U, List, Link, Attach, Signature
          Row(
            children: [
              _MiniFormatIcon(label: 'B', isBold: true, palette: palette),
              const SizedBox(width: 8),
              _MiniFormatIcon(label: 'I', isItalic: true, palette: palette),
              const SizedBox(width: 8),
              _MiniFormatIcon(label: 'U', isUnderline: true, palette: palette),
              const SizedBox(width: 14),
              Icon(
                Icons.format_list_bulleted_rounded,
                size: 16,
                color: palette.muted,
              ),
              const SizedBox(width: 14),
              Icon(Icons.link_rounded, size: 16, color: palette.muted),
              const SizedBox(width: 14),
              Icon(Icons.attach_file_rounded, size: 16, color: palette.muted),
              const SizedBox(width: 14),
              Icon(Icons.draw_outlined, size: 16, color: palette.muted),
            ],
          ),

          const SizedBox(height: 16),

          // Action Row: Send reply (accent pill), Schedule, Discard
          Row(
            children: [
              MouseRegion(
                cursor: isSending
                    ? SystemMouseCursors.basic
                    : SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: isSending ? null : onSend,
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 18,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: isSending
                          ? palette.accent.withValues(alpha: 0.6)
                          : palette.accent,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: Text(
                      isSending ? 'Sending…' : 'Send reply',
                      style: TextStyle(
                        color: palette.actionText,
                        fontSize: 12.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 14,
                    vertical: 8,
                  ),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(16),
                  ),
                  child: Text(
                    'Schedule',
                    style: TextStyle(
                      color: palette.text,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
              const Spacer(),
              Text(
                'Draft saved locally · Ctrl Enter to send',
                style: TextStyle(color: palette.muted, fontSize: 11),
              ),
              const SizedBox(width: 12),
              MouseRegion(
                cursor: SystemMouseCursors.click,
                child: GestureDetector(
                  onTap: onDiscard,
                  child: Text(
                    'Discard',
                    style: TextStyle(
                      color: palette.muted,
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _MiniFormatIcon extends StatelessWidget {
  final String label;
  final bool isBold;
  final bool isItalic;
  final bool isUnderline;
  final CelestialThemePalette palette;

  const _MiniFormatIcon({
    required this.label,
    this.isBold = false,
    this.isItalic = false,
    this.isUnderline = false,
    required this.palette,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 22,
      height: 22,
      alignment: Alignment.center,
      child: Text(
        label,
        style: TextStyle(
          color: palette.muted,
          fontSize: 12.5,
          fontWeight: isBold ? FontWeight.bold : FontWeight.w500,
          fontStyle: isItalic ? FontStyle.italic : FontStyle.normal,
          decoration: isUnderline
              ? TextDecoration.underline
              : TextDecoration.none,
        ),
      ),
    );
  }
}

Future<String?> _promptCustomCategoryDialog(
  BuildContext context,
  CelestialThemePalette palette,
) async {
  final ctrl = TextEditingController();
  final res = await showDialog<String>(
    context: context,
    builder: (ctx) => AlertDialog(
      backgroundColor: palette.content,
      title: const Text('New Custom Category'),
      content: TextField(
        controller: ctrl,
        autofocus: true,
        decoration: const InputDecoration(
          labelText: 'Category name',
          hintText: 'e.g. Newsletters, Receipts, VIP',
          border: OutlineInputBorder(),
          isDense: true,
        ),
        onSubmitted: (v) => Navigator.pop(ctx, v.trim().toLowerCase()),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(ctx),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop(ctx, ctrl.text.trim().toLowerCase()),
          child: const Text('Save'),
        ),
      ],
    ),
  );
  ctrl.dispose();
  if (res == null || res.trim().isEmpty) return null;
  return res.trim().toLowerCase();
}

/// Applies Celestial default colors in [CurrentStep.preStyling] so author
/// `<style>` sheets and inline `style="..."` attributes still take precedence.
class _CelestialPreStylingExtension extends HtmlExtension {
  final CelestialThemePalette palette;

  const _CelestialPreStylingExtension({required this.palette});

  @override
  Set<String> get supportedTags => const {
    'a',
    'h1',
    'h2',
    'h3',
    'h4',
    'h5',
    'h6',
    'strong',
    'b',
  };

  @override
  bool matches(ExtensionContext context) {
    return context.currentStep == CurrentStep.preStyling &&
        supportedTags.contains(context.elementName);
  }

  @override
  void beforeStyle(ExtensionContext context) {
    final style = context.style;
    if (style == null) return;
    if (context.elementName == 'a') {
      style.color = palette.accent;
      style.textDecorationColor = palette.accent.withValues(alpha: 0.55);
    } else {
      style.color = palette.text;
    }
  }
}

class _EmailPreExtension extends HtmlExtension {
  final CelestialThemePalette palette;
  final double maxContentWidth;

  const _EmailPreExtension({
    required this.palette,
    required this.maxContentWidth,
  });

  @override
  Set<String> get supportedTags => const {'pre'};

  @override
  StyledElement prepare(
    ExtensionContext context,
    List<StyledElement> children,
  ) {
    return StyledElement(
      name: 'pre',
      children: [],
      style: Style(
        display: Display.block,
        margin: Margins.symmetric(vertical: 10),
      ),
      node: context.node,
      elementId: context.id,
      elementClasses: context.classes.toList(),
    );
  }

  @override
  InlineSpan build(ExtensionContext context) {
    final rawText = (context.element?.text ?? context.innerHtml).trimRight();
    return WidgetSpan(
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: maxContentWidth),
        child: Container(
          width: double.infinity,
          margin: const EdgeInsets.symmetric(vertical: 6),
          decoration: BoxDecoration(
            color: palette.soft,
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: palette.border),
          ),
          child: SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.all(12),
            child: SelectableText(
              rawText,
              style: TextStyle(
                fontFamily: 'Consolas',
                fontFamilyFallback: const [
                  'Cascadia Code',
                  'Courier New',
                  'monospace',
                ],
                fontSize: 12.5,
                height: 1.5,
                color: palette.text,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _ParsedTableCell {
  final dom.Element element;
  final bool isHeader;
  final int colspan;
  final Color? backgroundColor;
  final TextAlign textAlign;

  const _ParsedTableCell({
    required this.element,
    required this.isHeader,
    required this.colspan,
    this.backgroundColor,
    required this.textAlign,
  });
}

class _ParsedTableRow {
  final bool isHeaderRow;
  final List<_ParsedTableCell> cells;

  const _ParsedTableRow({required this.isHeaderRow, required this.cells});
}

class _EmailTableExtension extends HtmlExtension {
  final CelestialThemePalette palette;
  final double maxContentWidth;
  final Map<String, Style> htmlStyle;
  final Future<void> Function(String?) onLinkTap;
  final List<HtmlExtension> Function() buildCellExtensions;

  const _EmailTableExtension({
    required this.palette,
    required this.maxContentWidth,
    required this.htmlStyle,
    required this.onLinkTap,
    required this.buildCellExtensions,
  });

  @override
  Set<String> get supportedTags => const {'table'};

  @override
  StyledElement prepare(
    ExtensionContext context,
    List<StyledElement> children,
  ) {
    return StyledElement(
      name: 'table',
      children: [],
      style: Style(
        display: Display.block,
        margin: Margins.symmetric(vertical: 10),
      ),
      node: context.node,
      elementId: context.id,
      elementClasses: context.classes.toList(),
    );
  }

  static Color? _parseCssColorToFlutter(String? style) {
    if (style == null || style.isEmpty) return null;
    final m = RegExp(
      r'(?:^|;)\s*background-color\s*:\s*([^;]+)',
      caseSensitive: false,
    ).firstMatch(style);
    if (m == null) return null;
    final raw = m.group(1)!.trim().toLowerCase();
    if (raw == 'transparent') return null;
    if (raw.startsWith('#')) {
      final hex = raw.substring(1);
      if (hex.length == 6) {
        final v = int.tryParse('FF$hex', radix: 16);
        if (v != null) return Color(v);
      } else if (hex.length == 3) {
        final expanded =
            'FF${hex[0]}${hex[0]}${hex[1]}${hex[1]}${hex[2]}${hex[2]}';
        final v = int.tryParse(expanded, radix: 16);
        if (v != null) return Color(v);
      }
    }
    final rgb = RegExp(
      r'^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([\d.]+))?\s*\)$',
    ).firstMatch(raw);
    if (rgb != null) {
      final r = int.tryParse(rgb.group(1)!) ?? 0;
      final g = int.tryParse(rgb.group(2)!) ?? 0;
      final b = int.tryParse(rgb.group(3)!) ?? 0;
      final a = double.tryParse(rgb.group(4) ?? '1.0') ?? 1.0;
      return Color.fromRGBO(r, g, b, a.clamp(0.0, 1.0));
    }
    return null;
  }

  static TextAlign _parseTextAlign(dom.Element el) {
    final style = (el.attributes['style'] ?? '').toLowerCase();
    final align = (el.attributes['align'] ?? '').toLowerCase();
    if (style.contains('text-align: center') || align == 'center') {
      return TextAlign.center;
    }
    if (style.contains('text-align: right') || align == 'right') {
      return TextAlign.right;
    }
    return TextAlign.left;
  }

  List<_ParsedTableRow> _extractRows(dom.Element table) {
    final rows = <_ParsedTableRow>[];
    void addTr(dom.Element tr, {required bool inThead}) {
      final cells = <_ParsedTableCell>[];
      bool hasTh = inThead;
      for (final c in tr.children) {
        final tag = (c.localName ?? '').toLowerCase();
        if (tag != 'td' && tag != 'th') continue;
        final isHeader = tag == 'th' || inThead;
        if (isHeader) hasTh = true;
        final colspan =
            (int.tryParse(c.attributes['colspan'] ?? '1') ?? 1).clamp(1, 12);
        cells.add(
          _ParsedTableCell(
            element: c,
            isHeader: isHeader,
            colspan: colspan,
            backgroundColor: _parseCssColorToFlutter(c.attributes['style']),
            textAlign: _parseTextAlign(c),
          ),
        );
      }
      if (cells.isNotEmpty) {
        rows.add(_ParsedTableRow(isHeaderRow: hasTh, cells: cells));
      }
    }

    for (final child in table.children) {
      final tag = (child.localName ?? '').toLowerCase();
      if (tag == 'tr') {
        addTr(child, inThead: false);
      } else if (tag == 'thead' || tag == 'tbody' || tag == 'tfoot') {
        final inThead = tag == 'thead';
        for (final grand in child.children) {
          if ((grand.localName ?? '').toLowerCase() == 'tr') {
            addTr(grand, inThead: inThead);
          }
        }
      }
    }
    return rows;
  }

  Widget _buildCellContent(_ParsedTableCell cell) {
    final wrapper = dom.Element.tag('div');
    final cellStyle = cell.element.attributes['style'];
    if (cellStyle != null && cellStyle.trim().isNotEmpty) {
      wrapper.attributes['style'] = cellStyle;
    }
    for (final node in cell.element.nodes) {
      wrapper.append(node.clone(true));
    }

    final cellHtmlStyle = Map<String, Style>.from(htmlStyle);
    cellHtmlStyle['body'] = Style(
      color: cell.isHeader ? palette.text : palette.textSecondary,
      fontSize: FontSize(cell.isHeader ? 13 : 13.5),
      fontWeight: cell.isHeader ? FontWeight.w600 : FontWeight.w400,
      textAlign: cell.textAlign,
      lineHeight: const LineHeight(1.5),
      margin: Margins.zero,
      padding: HtmlPaddings.zero,
    );

    final container = dom.Element.tag('body')..append(wrapper);
    return Html.fromElement(
      documentElement: container,
      shrinkWrap: true,
      onCssParseError: (css, messages) => '',
      onLinkTap: (url, _, _) => onLinkTap(url),
      extensions: buildCellExtensions(),
      style: cellHtmlStyle,
    );
  }

  @override
  InlineSpan build(ExtensionContext context) {
    final tableEl = context.element;
    if (tableEl == null) {
      return const WidgetSpan(child: SizedBox.shrink());
    }
    final rows = _extractRows(tableEl);
    if (rows.isEmpty) {
      return const WidgetSpan(child: SizedBox.shrink());
    }

    int maxCols = 0;
    bool usesColspan = false;
    for (final row in rows) {
      int spanSum = 0;
      for (final c in row.cells) {
        if (c.colspan > 1) usesColspan = true;
        spanSum += c.colspan;
      }
      if (spanSum > maxCols) maxCols = spanSum;
    }
    if (maxCols <= 0) {
      return const WidgetSpan(child: SizedBox.shrink());
    }

    final needsHorizontalScroll =
        maxCols > 4 || maxContentWidth < maxCols * 96.0;
    final renderWidth = needsHorizontalScroll
        ? math.max(maxContentWidth, maxCols * 130.0)
        : maxContentWidth;

    Widget tableBody;
    if (!usesColspan) {
      tableBody = Table(
        defaultVerticalAlignment: TableCellVerticalAlignment.middle,
        columnWidths: {
          for (int i = 0; i < maxCols; i++) i: const FlexColumnWidth(),
        },
        border: TableBorder.symmetric(
          inside: BorderSide(color: palette.border, width: 0.75),
        ),
        children: rows.map((row) {
          final rowBg = row.isHeaderRow
              ? palette.soft.withValues(alpha: 0.85)
              : null;
          final cells = List<Widget>.generate(maxCols, (colIdx) {
            if (colIdx >= row.cells.length) {
              return const SizedBox.shrink();
            }
            final cell = row.cells[colIdx];
            return Container(
              color: cell.backgroundColor ?? rowBg,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
              child: _buildCellContent(cell),
            );
          });
          return TableRow(children: cells);
        }).toList(),
      );
    } else {
      tableBody = Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          for (int r = 0; r < rows.length; r++)
            Container(
              decoration: BoxDecoration(
                color: rows[r].isHeaderRow
                    ? palette.soft.withValues(alpha: 0.85)
                    : null,
                border: r < rows.length - 1
                    ? Border(
                        bottom: BorderSide(color: palette.border, width: 0.75),
                      )
                    : null,
              ),
              child: IntrinsicHeight(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (int c = 0; c < rows[r].cells.length; c++)
                      Expanded(
                        flex: rows[r].cells[c].colspan,
                        child: Container(
                          decoration: BoxDecoration(
                            color: rows[r].cells[c].backgroundColor,
                            border: c < rows[r].cells.length - 1
                                ? Border(
                                    right: BorderSide(
                                      color: palette.border,
                                      width: 0.75,
                                    ),
                                  )
                                : null,
                          ),
                          padding: const EdgeInsets.symmetric(
                            horizontal: 12,
                            vertical: 9,
                          ),
                          child: _buildCellContent(rows[r].cells[c]),
                        ),
                      ),
                  ],
                ),
              ),
            ),
        ],
      );
    }

    final framed = Container(
      width: renderWidth,
      decoration: BoxDecoration(
        color: palette.soft.withValues(alpha: 0.25),
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: palette.border),
      ),
      clipBehavior: Clip.antiAlias,
      child: tableBody,
    );

    if (needsHorizontalScroll) {
      return WidgetSpan(
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: maxContentWidth),
            child: SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: framed,
            ),
          ),
        ),
      );
    }

    return WidgetSpan(
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 6),
        child: framed,
      ),
    );
  }
}

class _PlainTextEmailView extends StatefulWidget {
  final String text;
  final CelestialThemePalette palette;
  final Future<void> Function(String?) onLinkTap;

  const _PlainTextEmailView({
    required this.text,
    required this.palette,
    required this.onLinkTap,
  });

  @override
  State<_PlainTextEmailView> createState() => _PlainTextEmailViewState();
}

class _PlainTextEmailViewState extends State<_PlainTextEmailView> {
  final List<TapGestureRecognizer> _recognizers = [];

  static final RegExp _linkPattern = RegExp(
    r'((?:https?://|mailto:)[^\s<>"\])]+|\b[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}\b)',
    caseSensitive: false,
  );

  @override
  void dispose() {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();
    super.dispose();
  }

  List<InlineSpan> _buildLinkifiedSpans(
    String line,
    TextStyle baseStyle,
    TextStyle linkStyle,
  ) {
    final spans = <InlineSpan>[];
    int cursor = 0;
    for (final match in _linkPattern.allMatches(line)) {
      if (match.start > cursor) {
        spans.add(
          TextSpan(text: line.substring(cursor, match.start), style: baseStyle),
        );
      }
      var token = match.group(0)!;
      var trailing = '';
      while (token.isNotEmpty &&
          (token.endsWith('.') ||
              token.endsWith(',') ||
              token.endsWith(';') ||
              token.endsWith(')'))) {
        trailing = token[token.length - 1] + trailing;
        token = token.substring(0, token.length - 1);
      }
      final targetUrl =
          token.contains('@') &&
                  !token.toLowerCase().startsWith('http') &&
                  !token.toLowerCase().startsWith('mailto:')
              ? 'mailto:$token'
              : token;
      final rec = TapGestureRecognizer()
        ..onTap = () => widget.onLinkTap(targetUrl);
      _recognizers.add(rec);
      spans.add(TextSpan(text: token, style: linkStyle, recognizer: rec));
      if (trailing.isNotEmpty) {
        spans.add(TextSpan(text: trailing, style: baseStyle));
      }
      cursor = match.end;
    }
    if (cursor < line.length) {
      spans.add(TextSpan(text: line.substring(cursor), style: baseStyle));
    }
    if (spans.isEmpty) {
      spans.add(TextSpan(text: line, style: baseStyle));
    }
    return spans;
  }

  @override
  Widget build(BuildContext context) {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();

    final normalized = widget.text
        .replaceAll('\r\n', '\n')
        .replaceAll(RegExp(r'\n{3,}'), '\n\n')
        .trimRight();

    final normalStyle = TextStyle(
      color: widget.palette.textSecondary,
      fontSize: 14,
      height: 1.65,
      fontFamily: 'Segoe UI',
    );
    final quoteStyle = TextStyle(
      color: widget.palette.muted,
      fontSize: 13.5,
      height: 1.6,
      fontFamily: 'Segoe UI',
    );
    final linkStyle = TextStyle(
      color: widget.palette.accent,
      decoration: TextDecoration.underline,
      decorationColor: widget.palette.accent.withValues(alpha: 0.55),
      fontSize: 14,
      height: 1.65,
      fontFamily: 'Segoe UI',
    );

    final lines = normalized.split('\n');
    final children = <InlineSpan>[];
    for (int i = 0; i < lines.length; i++) {
      final line = lines[i];
      final isQuote = line.trimLeft().startsWith('>');
      children.addAll(
        _buildLinkifiedSpans(
          line,
          isQuote ? quoteStyle : normalStyle,
          linkStyle,
        ),
      );
      if (i < lines.length - 1) {
        children.add(const TextSpan(text: '\n'));
      }
    }

    return SelectableText.rich(TextSpan(children: children));
  }
}
