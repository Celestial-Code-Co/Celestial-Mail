import 'dart:async';
import 'dart:io';

import 'package:desktop_drop/desktop_drop.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:intl/intl.dart';

import '../../core/attachments/attachment_archive_builder.dart';
import '../../core/models/contact.dart';
import '../../core/models/email_message.dart';
import '../../core/rust/native_mail_service.dart';
import '../../core/theme/celestial_colors.dart';
import '../accounts/account_setup_dialog.dart';
import 'mail_provider.dart';

/// Full-workspace Compose View preserving the approved layout:
/// - Header: 'New message' with real draft status & 'Save draft' button
/// - From, To with Cc and Bcc toggle buttons
/// - Subject input
/// - Formatting bar & Body text editor
/// - Real local file attachment chips
/// - Action bar: 'Send' (accent pill), 'Schedule send', 'Attach file', 'Ctrl Enter to send', 'Discard'
class ComposeView extends ConsumerStatefulWidget {
  const ComposeView({super.key});

  @override
  ConsumerState<ComposeView> createState() => _ComposeViewState();
}

class _ComposeViewState extends ConsumerState<ComposeView> {
  final TextEditingController _toController = TextEditingController();
  final TextEditingController _ccController = TextEditingController();
  final TextEditingController _bccController = TextEditingController();
  final TextEditingController _replyToController = TextEditingController();
  final TextEditingController _subjectController = TextEditingController();
  final TextEditingController _bodyController = TextEditingController();

  bool _showCc = false;
  bool _showBcc = false;
  bool _showReplyTo = false;
  bool _isHtmlMode = true;
  String? _selectedAccountId;
  String? _selectedIdentityName;
  String? _selectedIdentityEmail;
  String? _draftId;
  String _draftStatusText = 'Draft not saved';
  final List<EmailAttachment> _attachments = [];
  List<Map<String, dynamic>> _templates = [];
  List<Map<String, dynamic>> _signatures = [];
  List<Map<String, dynamic>> _identities = [];
  List<ContactRecord> _contacts = [];
  DateTime? _scheduledAt;
  Timer? _autosaveTimer;
  bool _isSending = false;
  bool _isCompressingAttachments = false;
  bool _isSavingDraft = false;
  bool _isDraggingOver = false;

  Future<void> _addDroppedFiles(List<String> paths) async {
    for (final path in paths) {
      final file = File(path);
      if (!await file.exists()) continue;
      final size = await file.length();
      final name = file.uri.pathSegments.isNotEmpty
          ? file.uri.pathSegments.last
          : path;
      if (_attachments.any((a) => a.localPath == path)) continue;
      if (mounted) {
        setState(() {
          _attachments.add(
            EmailAttachment(
              id: 'att_${DateTime.now().microsecondsSinceEpoch}',
              fileName: name,
              fileSizeBytes: size,
              mimeType: _guessMimeType(name),
              localPath: path,
            ),
          );
        });
      }
    }
  }

  @override
  void initState() {
    super.initState();
    final mailState = ref.read(mailProvider);
    final prefill = mailState.composePrefill;
    if (prefill != null) {
      _draftId = prefill.draftId;
      _selectedAccountId = prefill.accountId;
      _toController.text = prefill.to;
      _ccController.text = prefill.cc;
      _subjectController.text = prefill.subject;
      _bodyController.text = prefill.bodyText;
      if (prefill.cc.isNotEmpty) _showCc = true;
    } else if (mailState.activeAccount.isValid) {
      _selectedAccountId = mailState.activeAccount.id;
    }
    _loadSignatureIfNew(prefill == null);
    _loadComposerResources();
    _autosaveTimer = Timer.periodic(const Duration(seconds: 25), (_) {
      if (mounted &&
          !_isSending &&
          (_subjectController.text.trim().isNotEmpty ||
              _bodyController.text.trim().isNotEmpty)) {
        _handleSaveDraft(silent: true);
      }
    });
  }

  Future<void> _loadComposerResources() async {
    try {
      final repo = ref.read(mailRepositoryProvider);
      final tpls = await repo.getEmailTemplates();
      final sigs = await repo.getEmailSignatures();
      final contacts = NativeMailService.instance.isReady
          ? await NativeMailService.instance.getContacts()
          : <ContactRecord>[];
      final accId = _selectedAccountId ?? ref.read(mailProvider).activeAccount.id;
      final idns = accId.isNotEmpty
          ? await repo.getAccountIdentities(accId)
          : <Map<String, dynamic>>[];
      if (!mounted) return;
      setState(() {
        _templates = tpls;
        _signatures = sigs;
        _identities = idns;
        _contacts = contacts;
      });
    } catch (_) {}
  }

  Future<void> _loadSignatureIfNew(bool isBlankCompose) async {
    if (!isBlankCompose) return;
    try {
      final settings = await ref.read(mailRepositoryProvider).getSettings();
      final sig = settings['signature']?.trim() ?? '';
      if (sig.isNotEmpty && mounted && _bodyController.text.isEmpty) {
        _bodyController.text = '\n\n--\n$sig';
      }
    } catch (_) {}
  }

  @override
  void dispose() {
    _autosaveTimer?.cancel();
    _toController.dispose();
    _ccController.dispose();
    _bccController.dispose();
    _replyToController.dispose();
    _subjectController.dispose();
    _bodyController.dispose();
    super.dispose();
  }

  void _wrapSelection(String prefix, String suffix) {
    final text = _bodyController.text;
    final sel = _bodyController.selection;
    final start = sel.isValid ? sel.start : text.length;
    final end = sel.isValid ? sel.end : text.length;
    final selected = text.substring(start, end);
    final updated =
        '${text.substring(0, start)}$prefix$selected$suffix${text.substring(end)}';
    _bodyController.value = TextEditingValue(
      text: updated,
      selection: TextSelection.collapsed(
        offset: start + prefix.length + selected.length + suffix.length,
      ),
    );
  }

  String _renderBodyHtml(String raw) {
    if (!_isHtmlMode) return '';
    final escaped = raw
        .replaceAll('&', '&amp;')
        .replaceAll('<', '&lt;')
        .replaceAll('>', '&gt;');
    return escaped
        .replaceAllMapped(RegExp(r'\*\*(.+?)\*\*'), (m) => '<b>${m.group(1)}</b>')
        .replaceAllMapped(RegExp(r'_(.+?)_'), (m) => '<i>${m.group(1)}</i>')
        .replaceAll('\n', '<br/>');
  }

  Future<void> _pickScheduledTime() async {
    final now = DateTime.now();
    final date = await showDatePicker(
      context: context,
      initialDate: now.add(const Duration(days: 1)),
      firstDate: now,
      lastDate: now.add(const Duration(days: 365)),
    );
    if (date == null || !mounted) return;
    final time = await showTimePicker(
      context: context,
      initialTime: const TimeOfDay(hour: 9, minute: 0),
    );
    if (time == null || !mounted) return;
    setState(() {
      _scheduledAt = DateTime(date.year, date.month, date.day, time.hour, time.minute);
    });
  }

  String _guessMimeType(String filename) {
    final lower = filename.toLowerCase();
    if (lower.endsWith('.pdf')) return 'application/pdf';
    if (lower.endsWith('.zip')) return 'application/zip';
    if (lower.endsWith('.png')) return 'image/png';
    if (lower.endsWith('.jpg') || lower.endsWith('.jpeg')) return 'image/jpeg';
    if (lower.endsWith('.txt')) return 'text/plain';
    if (lower.endsWith('.csv')) return 'text/csv';
    if (lower.endsWith('.json')) return 'application/json';
    return 'application/octet-stream';
  }

  Future<void> _handleAttachFile() async {
    final path = await ref.read(mailRepositoryProvider).pickLocalFile();
    if (path == null || path.isEmpty) return;

    final file = File(path);
    if (!await file.exists()) return;
    final size = await file.length();
    final name = path.split(RegExp(r'[/\\]')).last;

    if (mounted) {
      setState(() {
        _attachments.add(
          EmailAttachment(
            id: 'att_${DateTime.now().millisecondsSinceEpoch}',
            fileName: name,
            fileSizeBytes: size,
            mimeType: _guessMimeType(name),
            localPath: path,
          ),
        );
      });
    }
  }

  Future<void> _createZipFromAttachments() async {
    if (_isCompressingAttachments || _attachments.length < 2) return;
    final filePaths = _attachments
        .map((attachment) => attachment.localPath)
        .whereType<String>()
        .where((path) => path.trim().isNotEmpty)
        .toSet()
        .toList();
    if (filePaths.length < 2) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Add at least two different files to ZIP.'),
        ),
      );
      return;
    }

    setState(() => _isCompressingAttachments = true);
    try {
      final storageRoot = NativeMailService.instance.storageRoot;
      final outputDirectory = storageRoot == null
          ? Directory.systemTemp.path
          : '$storageRoot${Platform.pathSeparator}Exports';
      final result = await AttachmentArchiveBuilder.createZip(
        filePaths: filePaths,
        outputDirectory: outputDirectory,
      );
      final fileName = result.path.split(RegExp(r'[/\\]')).last;
      if (mounted) {
        setState(() {
          _attachments.add(
            EmailAttachment(
              id: 'att_${DateTime.now().microsecondsSinceEpoch}',
              fileName: fileName,
              fileSizeBytes: result.archiveBytes,
              mimeType: 'application/zip',
              localPath: result.path,
            ),
          );
        });
        final sizeMessage = result.bytesSaved > 0
            ? '${_formatAttachmentBytes(result.originalBytes)} → '
                  '${_formatAttachmentBytes(result.archiveBytes)} '
                  '(${result.percentSaved.toStringAsFixed(1)}% smaller)'
            : result.bytesSaved == 0
            ? 'The ZIP is the same size as the selected files combined.'
            : 'ZIP is ${_formatAttachmentBytes(-result.bytesSaved)} larger '
                  'than the selected files combined.';
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('ZIP created: $sizeMessage')));
      }
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text('Could not create ZIP: $error')));
      }
    } finally {
      if (mounted) setState(() => _isCompressingAttachments = false);
    }
  }

  String _formatAttachmentBytes(int bytes) {
    if (bytes < 1024) return '$bytes B';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
    return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
  }

  Future<void> _handleSaveDraft({bool silent = false}) async {
    if (_isSavingDraft) return;
    final mailState = ref.read(mailProvider);
    final accountId = _selectedAccountId ?? mailState.activeAccount.id;
    if (accountId.isEmpty) {
      if (!silent) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Connect an account before saving a draft.'),
          ),
        );
      }
      return;
    }

    setState(() => _isSavingDraft = true);
    try {
      final toList = _toController.text
          .split(',')
          .map((e) => e.trim())
          .where((e) => e.isNotEmpty)
          .toList();
      final ccList = _ccController.text
          .split(',')
          .map((e) => e.trim())
          .where((e) => e.isNotEmpty)
          .toList();
      final bccList = _bccController.text
          .split(',')
          .map((e) => e.trim())
          .where((e) => e.isNotEmpty)
          .toList();

      final draft = await ref
          .read(mailProvider.notifier)
          .saveDraft(
            id: _draftId,
            accountId: accountId,
            to: toList,
            cc: ccList,
            bcc: bccList,
            subject: _subjectController.text.trim(),
            bodyText: _bodyController.text,
          );

      if (mounted) {
        setState(() {
          _draftId = draft.id;
          _isSavingDraft = false;
          _draftStatusText =
              'Draft saved · ${DateFormat('h:mm a').format(DateTime.now())}';
        });
      }
    } catch (e) {
      if (mounted) {
        setState(() => _isSavingDraft = false);
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text('Failed to save draft: $e')));
      }
    }
  }

  Future<void> _handleSend() async {
    if (_isSending) return;

    final toText = _toController.text.trim();
    final subject = _subjectController.text.trim();
    final body = _bodyController.text;

    if (toText.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Please specify at least one recipient address.'),
        ),
      );
      return;
    }

    final toList = toText
        .split(',')
        .map((e) => e.trim())
        .where((e) => e.isNotEmpty)
        .toList();
    for (final recipient in toList) {
      if (!recipient.contains('@') || !recipient.contains('.')) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('Invalid recipient email address: $recipient'),
          ),
        );
        return;
      }
    }

    final ccList = _ccController.text
        .split(',')
        .map((e) => e.trim())
        .where((e) => e.isNotEmpty)
        .toList();
    final bccList = _bccController.text
        .split(',')
        .map((e) => e.trim())
        .where((e) => e.isNotEmpty)
        .toList();

    final allRecipients = [...toList, ...ccList, ...bccList]
        .map((e) => e.toLowerCase())
        .toList();
    if (allRecipients.toSet().length < allRecipients.length) {
      final proceedDup = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: const Text('Duplicate recipients detected'),
          content: const Text(
            'One or more addresses appear multiple times across To, Cc, or Bcc. Send anyway?',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Review'),
            ),
            ElevatedButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Send Anyway'),
            ),
          ],
        ),
      );
      if (proceedDup != true || !mounted) return;
    }

    final lowerBody = '${subject.toLowerCase()} ${body.toLowerCase()}';
    if (_attachments.isEmpty &&
        (lowerBody.contains('attached') ||
            lowerBody.contains('attachment') ||
            lowerBody.contains('enclosed') ||
            lowerBody.contains('see the file'))) {
      final proceedNoAtt = await showDialog<bool>(
        context: context,
        builder: (ctx) => AlertDialog(
          title: const Text('Missing attachment?'),
          content: const Text(
            'Your message mentions an attachment, but no files are attached. Send anyway?',
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx, false),
              child: const Text('Go Back'),
            ),
            ElevatedButton(
              onPressed: () => Navigator.pop(ctx, true),
              child: const Text('Send Without Attachment'),
            ),
          ],
        ),
      );
      if (proceedNoAtt != true || !mounted) return;
    }

    final mailState = ref.read(mailProvider);
    final accountId =
        (_selectedAccountId != null &&
            mailState.accounts.any((a) => a.id == _selectedAccountId))
        ? _selectedAccountId!
        : mailState.activeAccount.id;

    if (accountId.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text(
            'No sending account found. Please connect an email account first.',
          ),
        ),
      );
      return;
    }

    setState(() => _isSending = true);
    final undoSeconds = mailState.undoSendSeconds;
    if (undoSeconds > 0) {
      final messenger = ScaffoldMessenger.of(context);
      messenger.hideCurrentSnackBar();
      messenger.showSnackBar(
        SnackBar(
          content: Text('Sending in $undoSeconds seconds…'),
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
            fromAccountId: accountId,
            to: toList,
            cc: ccList,
            bcc: bccList,
            subject: subject.isEmpty ? '(No subject)' : subject,
            bodyText: body,
            bodyHtml: _isHtmlMode ? _renderBodyHtml(body) : null,
            attachments: _attachments,
            honorUndoSendDelay: _scheduledAt == null,
            replyTo: _replyToController.text.trim().isNotEmpty
                ? _replyToController.text.trim()
                : null,
            scheduledAt: _scheduledAt,
            identityName: _selectedIdentityName,
            identityEmail: _selectedIdentityEmail,
          );

      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text(
              'Email delivered successfully via SMTP and saved to Sent folder.',
            ),
            backgroundColor: Color(0xFF1E3A8A),
            duration: Duration(seconds: 3),
          ),
        );
      }
    } on SendCancelledException {
      if (mounted) {
        setState(() => _isSending = false);
        ScaffoldMessenger.of(context).hideCurrentSnackBar();
      }
    } catch (e) {
      if (mounted) {
        // Preserve draft and show real SMTP error
        setState(() => _isSending = false);
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              'SMTP Sending Error: ${e.toString().replaceFirst('Exception: ', '')}\nYour message draft has been preserved.',
            ),
            backgroundColor: const Color(0xFF991B1B),
            duration: const Duration(seconds: 7),
          ),
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);
    final hasAccounts = mailState.accounts.isNotEmpty;
    final currentAccount = hasAccounts
        ? mailState.accounts.firstWhere(
            (a) => a.id == _selectedAccountId,
            orElse: () => mailState.activeAccount.isValid
                ? mailState.activeAccount
                : mailState.accounts.first,
          )
        : null;

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.enter, control: true):
            _handleSend,
      },
      child: Focus(
        autofocus: true,
        child: DropTarget(
          onDragEntered: (_) => setState(() => _isDraggingOver = true),
          onDragExited: (_) => setState(() => _isDraggingOver = false),
          onDragDone: (details) async {
            setState(() => _isDraggingOver = false);
            await _addDroppedFiles(details.files.map((f) => f.path).toList());
          },
          child: Container(
            decoration: BoxDecoration(
              color: palette.content,
              border: _isDraggingOver
                  ? Border.all(color: palette.accent, width: 2)
                  : null,
            ),
            padding: const EdgeInsets.fromLTRB(32, 24, 32, 24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // 1. Top Header Row: 'New message' & 'Save draft'
                Row(
                  children: [
                    Container(
                      width: 40,
                      height: 40,
                      decoration: BoxDecoration(
                        color: palette.accent.withValues(alpha: 0.12),
                        borderRadius: BorderRadius.circular(12),
                      ),
                      child: Icon(
                        Icons.edit_outlined,
                        color: palette.accent,
                        size: 19,
                      ),
                    ),
                    const SizedBox(width: 12),
                    Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'New message',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 22,
                            fontWeight: FontWeight.w700,
                            letterSpacing: -0.3,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          'Compose an email',
                          style: TextStyle(
                            color: palette.muted,
                            fontSize: 11.5,
                          ),
                        ),
                      ],
                    ),
                    const Spacer(),
                    Text(
                      _draftStatusText,
                      style: TextStyle(color: palette.muted, fontSize: 12),
                    ),
                    const SizedBox(width: 14),
                    MouseRegion(
                      cursor: SystemMouseCursors.click,
                      child: GestureDetector(
                        onTap: _handleSaveDraft,
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 14,
                            vertical: 7,
                          ),
                          decoration: BoxDecoration(
                            color: palette.soft,
                            borderRadius: BorderRadius.circular(8),
                          ),
                          child: Text(
                            _isSavingDraft ? 'Saving…' : 'Save draft',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ],
                ),

                const SizedBox(height: 20),

                // 2. Form Box (From, To, Cc/Bcc, Subject)
                Container(
                  padding: const EdgeInsets.all(16),
                  decoration: BoxDecoration(
                    color: palette.content,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(color: palette.border, width: 1.0),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      // From Row (Dynamic Account Selector)
                      Row(
                        children: [
                          SizedBox(
                            width: 60,
                            child: Text(
                              'From',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 13,
                              ),
                            ),
                          ),
                          if (!hasAccounts) ...[
                            Text(
                              'No accounts connected',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 13,
                                fontStyle: FontStyle.italic,
                              ),
                            ),
                            const SizedBox(width: 12),
                            TextButton(
                              onPressed: () {
                                showDialog(
                                  context: context,
                                  barrierColor: Colors.black.withValues(
                                    alpha: 0.65,
                                  ),
                                  builder: (ctx) => const AccountSetupDialog(),
                                );
                              },
                              child: Text(
                                'Add account',
                                style: TextStyle(
                                  color: palette.accent,
                                  fontSize: 12.5,
                                ),
                              ),
                            ),
                          ] else ...[
                            DropdownButtonHideUnderline(
                              child: DropdownButton<String>(
                                value: currentAccount!.id,
                                dropdownColor: palette.content,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13,
                                  fontWeight: FontWeight.w500,
                                ),
                                icon: Icon(
                                  Icons.keyboard_arrow_down_rounded,
                                  size: 16,
                                  color: palette.muted,
                                ),
                                onChanged: (val) {
                                  if (val != null) {
                                    setState(() {
                                      _selectedAccountId = val;
                                      _selectedIdentityName = null;
                                      _selectedIdentityEmail = null;
                                    });
                                    _loadComposerResources();
                                  }
                                },
                                items: mailState.accounts.map((acc) {
                                  return DropdownMenuItem<String>(
                                    value: acc.id,
                                    child: Text(
                                      '${acc.displayName} <${acc.emailAddress}> · ${acc.providerLabel}',
                                    ),
                                  );
                                }).toList(),
                              ),
                            ),
                            if (_identities.isNotEmpty) ...[
                              const SizedBox(width: 10),
                              PopupMenuButton<Map<String, dynamic>>(
                                tooltip: 'Select sending identity',
                                onSelected: (idn) {
                                  setState(() {
                                    _selectedIdentityName =
                                        idn['display_name']?.toString();
                                    _selectedIdentityEmail =
                                        idn['email']?.toString();
                                    final rt = idn['reply_to']?.toString();
                                    if (rt != null && rt.isNotEmpty) {
                                      _replyToController.text = rt;
                                      _showReplyTo = true;
                                    }
                                  });
                                },
                                itemBuilder: (_) => _identities.map((idn) {
                                  return PopupMenuItem<Map<String, dynamic>>(
                                    value: idn,
                                    child: Text(
                                      '${idn['display_name']} <${idn['email']}>',
                                    ),
                                  );
                                }).toList(),
                                child: Chip(
                                  label: Text(
                                    _selectedIdentityEmail ?? 'Identity',
                                    style: const TextStyle(fontSize: 11),
                                  ),
                                ),
                              ),
                            ],
                          ],
                        ],
                      ),

                      const Divider(height: 20, thickness: 0.8),

                      // To Row
                      Row(
                        children: [
                          SizedBox(
                            width: 60,
                            child: Text(
                              'To',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 13,
                              ),
                            ),
                          ),
                          Expanded(
                            child: TextField(
                              controller: _toController,
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 13,
                              ),
                              decoration: InputDecoration(
                                hintText:
                                    'recipient@example.com (comma-separated)',
                                hintStyle: TextStyle(
                                  color: palette.muted.withValues(alpha: 0.6),
                                  fontSize: 13,
                                ),
                                border: InputBorder.none,
                                isDense: true,
                                contentPadding: EdgeInsets.zero,
                              ),
                            ),
                          ),
                          _SmallTagBtn(
                            label: 'Cc',
                            isActive: _showCc,
                            onTap: () => setState(() => _showCc = !_showCc),
                          ),
                          const SizedBox(width: 8),
                          _SmallTagBtn(
                            label: 'Bcc',
                            isActive: _showBcc,
                            onTap: () => setState(() => _showBcc = !_showBcc),
                          ),
                          const SizedBox(width: 8),
                          _SmallTagBtn(
                            label: 'Reply-To',
                            isActive: _showReplyTo,
                            onTap: () =>
                                setState(() => _showReplyTo = !_showReplyTo),
                          ),
                          if (_contacts.isNotEmpty) ...[
                            const SizedBox(width: 8),
                            PopupMenuButton<String>(
                              tooltip: 'Insert contact',
                              onSelected: (email) {
                                final cur = _toController.text.trim();
                                _toController.text = cur.isEmpty
                                    ? email
                                    : '$cur, $email';
                              },
                              itemBuilder: (_) => _contacts.take(25).map((c) {
                                return PopupMenuItem<String>(
                                  value: c.email,
                                  child: Text('${c.displayName} <${c.email}>'),
                                );
                              }).toList(),
                              child: Icon(
                                Icons.contacts_outlined,
                                size: 17,
                                color: palette.accent,
                              ),
                            ),
                          ],
                        ],
                      ),

                      if (_showReplyTo) ...[
                        const Divider(height: 20, thickness: 0.8),
                        Row(
                          children: [
                            SizedBox(
                              width: 60,
                              child: Text(
                                'Reply-To',
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 13,
                                ),
                              ),
                            ),
                            Expanded(
                              child: TextField(
                                controller: _replyToController,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13,
                                ),
                                decoration: InputDecoration(
                                  hintText: 'custom-reply-to@domain.com',
                                  hintStyle: TextStyle(
                                    color: palette.muted.withValues(alpha: 0.6),
                                    fontSize: 13,
                                  ),
                                  border: InputBorder.none,
                                  isDense: true,
                                  contentPadding: EdgeInsets.zero,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ],

                      if (_showCc) ...[
                        const Divider(height: 20, thickness: 0.8),
                        Row(
                          children: [
                            SizedBox(
                              width: 60,
                              child: Text(
                                'Cc',
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 13,
                                ),
                              ),
                            ),
                            Expanded(
                              child: TextField(
                                controller: _ccController,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13,
                                ),
                                decoration: InputDecoration(
                                  hintText: 'Add Cc recipients',
                                  hintStyle: TextStyle(
                                    color: palette.muted.withValues(alpha: 0.6),
                                    fontSize: 13,
                                  ),
                                  border: InputBorder.none,
                                  isDense: true,
                                  contentPadding: EdgeInsets.zero,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ],

                      if (_showBcc) ...[
                        const Divider(height: 20, thickness: 0.8),
                        Row(
                          children: [
                            SizedBox(
                              width: 60,
                              child: Text(
                                'Bcc',
                                style: TextStyle(
                                  color: palette.muted,
                                  fontSize: 13,
                                ),
                              ),
                            ),
                            Expanded(
                              child: TextField(
                                controller: _bccController,
                                style: TextStyle(
                                  color: palette.text,
                                  fontSize: 13,
                                ),
                                decoration: InputDecoration(
                                  hintText: 'Add Bcc recipients',
                                  hintStyle: TextStyle(
                                    color: palette.muted.withValues(alpha: 0.6),
                                    fontSize: 13,
                                  ),
                                  border: InputBorder.none,
                                  isDense: true,
                                  contentPadding: EdgeInsets.zero,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ],

                      const Divider(height: 20, thickness: 0.8),

                      // Subject Row
                      Row(
                        children: [
                          SizedBox(
                            width: 60,
                            child: Text(
                              'Subject',
                              style: TextStyle(
                                color: palette.muted,
                                fontSize: 13,
                              ),
                            ),
                          ),
                          Expanded(
                            child: TextField(
                              controller: _subjectController,
                              style: TextStyle(
                                color: palette.text,
                                fontSize: 13,
                                fontWeight: FontWeight.w500,
                              ),
                              decoration: InputDecoration(
                                hintText: 'Subject',
                                hintStyle: TextStyle(
                                  color: palette.muted.withValues(alpha: 0.6),
                                  fontSize: 13,
                                ),
                                border: InputBorder.none,
                                isDense: true,
                                contentPadding: EdgeInsets.zero,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),

                const SizedBox(height: 12),

                // Attachments stay directly below Subject and before formatting.
                Container(
                  width: double.infinity,
                  padding: const EdgeInsets.all(12),
                  decoration: BoxDecoration(
                    color: palette.soft,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: palette.border),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Icon(
                            Icons.attach_file_rounded,
                            size: 16,
                            color: palette.textSecondary,
                          ),
                          const SizedBox(width: 8),
                          Text(
                            'Attachments${_attachments.isEmpty ? '' : ' · ${_attachments.length}'}',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                          const Spacer(),
                          TextButton.icon(
                            onPressed: _handleAttachFile,
                            icon: const Icon(Icons.add_rounded, size: 16),
                            label: const Text('Attach files'),
                          ),
                          Tooltip(
                            message: 'Packages all attached files; originals are kept.',
                            child: TextButton.icon(
                              onPressed:
                                  _attachments.length >= 2 &&
                                      !_isCompressingAttachments
                                  ? _createZipFromAttachments
                                  : null,
                              icon: const Icon(Icons.archive_rounded, size: 16),
                              label: Text(
                                _isCompressingAttachments
                                    ? 'Creating ZIP…'
                                    : 'Create ZIP',
                              ),
                            ),
                          ),
                        ],
                      ),
                      if (_attachments.isEmpty)
                        Padding(
                          padding: const EdgeInsets.fromLTRB(24, 0, 0, 4),
                          child: Text(
                            'Drop files into this window or choose files to attach.',
                            style: TextStyle(
                              color: palette.muted,
                              fontSize: 11.5,
                            ),
                          ),
                        )
                      else ...[
                        const SizedBox(height: 8),
                        Wrap(
                          spacing: 8,
                          runSpacing: 8,
                          children: _attachments.map((att) {
                            return Container(
                              constraints: const BoxConstraints(maxWidth: 360),
                              padding: const EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 7,
                              ),
                              decoration: BoxDecoration(
                                color: palette.attachment,
                                borderRadius: BorderRadius.circular(8),
                                border: Border.all(
                                  color: palette.attachmentBorder,
                                ),
                              ),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Icon(
                                    Icons.insert_drive_file_outlined,
                                    size: 15,
                                    color: palette.textSecondary,
                                  ),
                                  const SizedBox(width: 7),
                                  Flexible(
                                    child: Text(
                                      '${att.fileName} · ${att.formattedSize}',
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(
                                        color: palette.text,
                                        fontSize: 12,
                                        fontWeight: FontWeight.w500,
                                      ),
                                    ),
                                  ),
                                  const SizedBox(width: 6),
                                  IconButton(
                                    tooltip: 'Remove ${att.fileName}',
                                    onPressed: () => setState(
                                      () => _attachments.remove(att),
                                    ),
                                    visualDensity: VisualDensity.compact,
                                    constraints: const BoxConstraints.tightFor(
                                      width: 26,
                                      height: 26,
                                    ),
                                    padding: EdgeInsets.zero,
                                    icon: Icon(
                                      Icons.close_rounded,
                                      size: 14,
                                      color: palette.muted,
                                    ),
                                  ),
                                ],
                              ),
                            );
                          }).toList(),
                        ),
                      ],
                    ],
                  ),
                ),

                const SizedBox(height: 12),

                // 3. Text Formatting Bar
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 14,
                    vertical: 8,
                  ),
                  decoration: BoxDecoration(
                    color: palette.content,
                    borderRadius: BorderRadius.circular(8),
                    border: Border.all(color: palette.border, width: 1.0),
                  ),
                  child: Row(
                    children: [
                      Text(
                        'Inter',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      const SizedBox(width: 2),
                      Icon(
                        Icons.keyboard_arrow_down_rounded,
                        size: 14,
                        color: palette.muted,
                      ),
                      const SizedBox(width: 14),
                      Text(
                        '14',
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                      const SizedBox(width: 2),
                      Icon(
                        Icons.keyboard_arrow_down_rounded,
                        size: 14,
                        color: palette.muted,
                      ),
                      const SizedBox(width: 16),
                      InkWell(
                        onTap: () => _wrapSelection('**', '**'),
                        child: _FormatTextBtn(
                          label: 'B',
                          isBold: true,
                          palette: palette,
                        ),
                      ),
                      const SizedBox(width: 8),
                      InkWell(
                        onTap: () => _wrapSelection('_', '_'),
                        child: _FormatTextBtn(
                          label: 'I',
                          isItalic: true,
                          palette: palette,
                        ),
                      ),
                      const SizedBox(width: 8),
                      InkWell(
                        onTap: () => _wrapSelection('<u>', '</u>'),
                        child: _FormatTextBtn(
                          label: 'U',
                          isUnderline: true,
                          palette: palette,
                        ),
                      ),
                      const SizedBox(width: 14),
                      InkWell(
                        onTap: () => _wrapSelection('\n• ', ''),
                        child: Text(
                          '• List',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ),
                      const SizedBox(width: 14),
                      InkWell(
                        onTap: () => _wrapSelection('\n1. ', ''),
                        child: Text(
                          '1. List',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ),
                      const SizedBox(width: 14),
                      InkWell(
                        onTap: () => _wrapSelection('[Link](https://', ')'),
                        child: Text(
                          'Link',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ),
                      const SizedBox(width: 14),
                      InkWell(
                        onTap: _handleAttachFile,
                        child: Text(
                          'Image',
                          style: TextStyle(color: palette.muted, fontSize: 12),
                        ),
                      ),
                      const SizedBox(width: 12),
                      PopupMenuButton<String>(
                        tooltip: 'Mode, Signature, Templates & AI',
                        onSelected: (val) async {
                          if (val == 'toggle_mode') {
                            setState(() => _isHtmlMode = !_isHtmlMode);
                          } else if (val.startsWith('sig:')) {
                            final sigText = val.substring(4);
                            _bodyController.text =
                                '${_bodyController.text}\n\n--\n$sigText';
                          } else if (val.startsWith('tpl:')) {
                            final id = val.substring(4);
                            final tpl = _templates
                                .where((t) => t['id'] == id)
                                .firstOrNull;
                            if (tpl != null) {
                              setState(() {
                                if (_subjectController.text.isEmpty) {
                                  _subjectController.text =
                                      tpl['subject']?.toString() ?? '';
                                }
                                _bodyController.text =
                                    tpl['body_text']?.toString() ?? '';
                              });
                            }
                          } else if (val == 'save_tpl') {
                            await ref
                                .read(mailRepositoryProvider)
                                .saveEmailTemplate({
                                  'name': _subjectController.text.trim().isEmpty
                                      ? 'Template'
                                      : _subjectController.text.trim(),
                                  'subject': _subjectController.text.trim(),
                                  'body_text': _bodyController.text,
                                });
                            await _loadComposerResources();
                          }
                        },
                        itemBuilder: (_) => [
                          PopupMenuItem(
                            value: 'toggle_mode',
                            child: Text(
                              _isHtmlMode
                                  ? 'Switch to Plain Text'
                                  : 'Switch to HTML Rich Text',
                            ),
                          ),
                          const PopupMenuDivider(),
                          ..._signatures.map(
                            (s) => PopupMenuItem(
                              value: 'sig:${s['content_text'] ?? ''}',
                              child: Text('Insert Signature: ${s['name']}'),
                            ),
                          ),
                          ..._templates.map(
                            (t) => PopupMenuItem(
                              value: 'tpl:${t['id']}',
                              child: Text('Use Template: ${t['name']}'),
                            ),
                          ),
                          const PopupMenuItem(
                            value: 'save_tpl',
                            child: Text('Save current as Template'),
                          ),
                        ],
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Text(
                              _isHtmlMode ? 'HTML · More' : 'Plain · More',
                              style: TextStyle(
                                color: palette.accent,
                                fontSize: 12,
                                fontWeight: FontWeight.w500,
                              ),
                            ),
                            Icon(
                              Icons.keyboard_arrow_down_rounded,
                              size: 14,
                              color: palette.accent,
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),

                const SizedBox(height: 12),

                // 4. Message Body Editor
                Expanded(
                  child: Container(
                    padding: const EdgeInsets.all(16),
                    decoration: BoxDecoration(
                      color: palette.content,
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: palette.border, width: 1.0),
                    ),
                    child: TextField(
                      controller: _bodyController,
                      maxLines: null,
                      expands: true,
                      textAlignVertical: TextAlignVertical.top,
                      style: TextStyle(
                        color: palette.text,
                        fontSize: 13.5,
                        height: 1.6,
                      ),
                      decoration: InputDecoration(
                        hintText: 'Compose your message...',
                        hintStyle: TextStyle(
                          color: palette.muted,
                          fontSize: 13.5,
                        ),
                        border: InputBorder.none,
                      ),
                    ),
                  ),
                ),

                const SizedBox(height: 14),

                // Send and draft actions remain below the editor.
                Row(
                  children: [
                    MouseRegion(
                      cursor: _isSending
                          ? SystemMouseCursors.basic
                          : SystemMouseCursors.click,
                      child: GestureDetector(
                        onTap: _isSending ? null : _handleSend,
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 24,
                            vertical: 10,
                          ),
                          decoration: BoxDecoration(
                            color: _isSending
                                ? palette.accent.withValues(alpha: 0.6)
                                : palette.accent,
                            borderRadius: BorderRadius.circular(20),
                          ),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (_isSending) ...[
                                SizedBox(
                                  width: 14,
                                  height: 14,
                                  child: CircularProgressIndicator(
                                    strokeWidth: 2,
                                    color: palette.actionText,
                                  ),
                                ),
                                const SizedBox(width: 8),
                              ],
                              Text(
                                _isSending
                                    ? 'Sending…'
                                    : _scheduledAt != null
                                    ? 'Schedule (${DateFormat('MMM d h:mm a').format(_scheduledAt!)})'
                                    : 'Send',
                                style: TextStyle(
                                  color: palette.actionText,
                                  fontSize: 13,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),

                    const SizedBox(width: 10),
                    OutlinedButton.icon(
                      onPressed: _isSending ? null : _pickScheduledTime,
                      icon: const Icon(Icons.schedule_send_outlined, size: 15),
                      label: Text(
                        _scheduledAt == null ? 'Schedule' : 'Change time',
                      ),
                    ),

                    const SizedBox(width: 16),

                    Text(
                      'Ctrl Enter to send',
                      style: TextStyle(color: palette.muted, fontSize: 11.5),
                    ),

                    const Spacer(),

                    MouseRegion(
                      cursor: SystemMouseCursors.click,
                      child: GestureDetector(
                        onTap: () {
                          ref.read(mailProvider.notifier).closeCompose();
                        },
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 16,
                            vertical: 9,
                          ),
                          decoration: BoxDecoration(
                            color: palette.soft,
                            borderRadius: BorderRadius.circular(8),
                          ),
                          child: Text(
                            'Discard',
                            style: TextStyle(
                              color: palette.text,
                              fontSize: 12.5,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _SmallTagBtn extends StatelessWidget {
  final String label;
  final bool isActive;
  final VoidCallback onTap;

  const _SmallTagBtn({
    required this.label,
    required this.isActive,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      child: GestureDetector(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          decoration: BoxDecoration(
            color: isActive ? palette.accent : (palette.soft),
            borderRadius: BorderRadius.circular(6),
          ),
          child: Text(
            label,
            style: TextStyle(
              color: isActive ? palette.actionText : palette.muted,
              fontSize: 11.5,
              fontWeight: FontWeight.w600,
            ),
          ),
        ),
      ),
    );
  }
}

class _FormatTextBtn extends StatelessWidget {
  final String label;
  final bool isBold;
  final bool isItalic;
  final bool isUnderline;
  final CelestialThemePalette palette;

  const _FormatTextBtn({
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
