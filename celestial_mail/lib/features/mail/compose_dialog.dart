import 'dart:io';
import 'package:desktop_drop/desktop_drop.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import '../../core/theme/celestial_colors.dart';
import '../../core/theme/celestial_glass.dart';
import '../../core/widgets/celestial_button.dart';
import '../../core/models/email_message.dart';
import 'mail_provider.dart';

class ComposeDialog extends ConsumerStatefulWidget {
  const ComposeDialog({super.key});

  @override
  ConsumerState<ComposeDialog> createState() => _ComposeDialogState();
}

class _ComposeDialogState extends ConsumerState<ComposeDialog> {
  final TextEditingController _toController = TextEditingController();
  final TextEditingController _ccController = TextEditingController();
  final TextEditingController _bccController = TextEditingController();
  final TextEditingController _subjectController = TextEditingController();
  final TextEditingController _bodyController = TextEditingController();

  bool _showCc = false;
  bool _showBcc = false;
  late String _selectedAccountId;
  final List<EmailAttachment> _attachments = [];
  bool _isDraggingOver = false;

  Future<void> _addDroppedFiles(List<String> paths) async {
    for (final path in paths) {
      final file = File(path);
      if (!await file.exists()) continue;
      final size = await file.length();
      final name = file.uri.pathSegments.isNotEmpty ? file.uri.pathSegments.last : path;
      if (_attachments.any((a) => a.localPath == path)) continue;
      if (mounted) {
        setState(() {
          _attachments.add(EmailAttachment(
            id: 'att_${DateTime.now().microsecondsSinceEpoch}',
            fileName: name,
            fileSizeBytes: size,
            mimeType: 'application/octet-stream',
            localPath: path,
          ));
        });
      }
    }
  }

  @override
  void initState() {
    super.initState();
    final mailState = ref.read(mailProvider);
    _selectedAccountId = mailState.activeAccount.id;
  }

  @override
  void dispose() {
    _toController.dispose();
    _ccController.dispose();
    _bccController.dispose();
    _subjectController.dispose();
    _bodyController.dispose();
    super.dispose();
  }

  Future<void> _handleSend() async {
    final toText = _toController.text.trim();
    if (toText.isEmpty) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Please specify at least one recipient (To)')),
      );
      return;
    }

    final toList = toText.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
    final ccList = _ccController.text.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
    final bccList = _bccController.text.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();

    try {
      await ref.read(mailProvider.notifier).sendEmail(
            fromAccountId: _selectedAccountId,
            to: toList,
            cc: ccList,
            bcc: bccList,
            subject: _subjectController.text.trim().isEmpty ? '(No Subject)' : _subjectController.text.trim(),
            bodyText: _bodyController.text,
            attachments: _attachments,
          );
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Message sent via SMTP and saved to Sent folder.')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('SMTP send failed: $e\nDraft preserved.')),
        );
      }
    }
  }

  Future<void> _pickAttachment() async {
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
            mimeType: 'application/octet-stream',
            localPath: path,
          ),
        );
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final mailState = ref.watch(mailProvider);

    return Center(
      child: Material(
        color: Colors.transparent,
        child: Container(
          width: 780,
          height: 600,
          constraints: const BoxConstraints(maxWidth: 850, maxHeight: 680),
          child: DropTarget(
            onDragEntered: (_) => setState(() => _isDraggingOver = true),
            onDragExited: (_) => setState(() => _isDraggingOver = false),
            onDragDone: (details) async {
              setState(() => _isDraggingOver = false);
              await _addDroppedFiles(details.files.map((f) => f.path).toList());
            },
            child: Container(
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(20),
                border: _isDraggingOver
                    ? Border.all(color: palette.accent, width: 2)
                    : null,
              ),
              child: CelestialGlassPanel(
            borderRadius: 20,
            padding: EdgeInsets.zero,
            child: Column(
              children: [
                // Modal Window Header
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                  decoration: BoxDecoration(
                    color: palette.glassContent,
                    borderRadius: const BorderRadius.vertical(top: Radius.circular(20)),
                    border: Border(bottom: BorderSide(color: palette.line.withValues(alpha: 0.3))),
                  ),
                  child: Row(
                    children: [
                      Icon(Icons.edit_note_rounded, size: 20, color: palette.accent),
                      const SizedBox(width: 8),
                      Text(
                        'New Message',
                        style: TextStyle(
                          fontSize: 14,
                          fontWeight: FontWeight.w700,
                          color: palette.text,
                        ),
                      ),
                      const Spacer(),
                      IconButton(
                        icon: Icon(Icons.close_rounded, size: 18, color: palette.muted),
                        onPressed: () => ref.read(mailProvider.notifier).setComposeOpen(false),
                        tooltip: 'Discard / Close',
                        visualDensity: VisualDensity.compact,
                        padding: EdgeInsets.zero,
                        constraints: const BoxConstraints(),
                      ),
                    ],
                  ),
                ),

                // From Account Selector
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
                  child: Row(
                    children: [
                      SizedBox(
                        width: 50,
                        child: Text(
                          'From:',
                          style: TextStyle(fontSize: 12, color: palette.muted, fontWeight: FontWeight.w500),
                        ),
                      ),
                      Expanded(
                        child: DropdownButtonHideUnderline(
                          child: DropdownButton<String>(
                            value: _selectedAccountId,
                            dropdownColor: palette.surface,
                            style: TextStyle(fontSize: 12, color: palette.text),
                            items: mailState.accounts.map((acc) {
                              return DropdownMenuItem(
                                value: acc.id,
                                child: Text('${acc.displayName} <${acc.emailAddress}>'),
                              );
                            }).toList(),
                            onChanged: (val) {
                              if (val != null) setState(() => _selectedAccountId = val);
                            },
                          ),
                        ),
                      ),
                      TextButton(
                        onPressed: () => setState(() => _showCc = !_showCc),
                        child: Text('Cc', style: TextStyle(fontSize: 11, color: _showCc ? palette.accent : palette.muted)),
                      ),
                      TextButton(
                        onPressed: () => setState(() => _showBcc = !_showBcc),
                        child: Text('Bcc', style: TextStyle(fontSize: 11, color: _showBcc ? palette.accent : palette.muted)),
                      ),
                    ],
                  ),
                ),
                Divider(color: palette.line.withValues(alpha: 0.25), height: 1),

                // To Field
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
                  child: Row(
                    children: [
                      SizedBox(
                        width: 50,
                        child: Text(
                          'To:',
                          style: TextStyle(fontSize: 12, color: palette.muted, fontWeight: FontWeight.w500),
                        ),
                      ),
                      Expanded(
                        child: TextField(
                          controller: _toController,
                          style: TextStyle(fontSize: 13, color: palette.text),
                          decoration: InputDecoration(
                            hintText: 'Recipient email addresses (separated by commas)',
                            hintStyle: TextStyle(fontSize: 12, color: palette.muted.withValues(alpha: 0.6)),
                            border: InputBorder.none,
                            isDense: true,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
                Divider(color: palette.line.withValues(alpha: 0.25), height: 1),

                // Cc Field (optional)
                if (_showCc) ...[
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 50,
                          child: Text('Cc:', style: TextStyle(fontSize: 12, color: palette.muted)),
                        ),
                        Expanded(
                          child: TextField(
                            controller: _ccController,
                            style: TextStyle(fontSize: 13, color: palette.text),
                            decoration: const InputDecoration(
                              hintText: 'Cc recipients',
                              border: InputBorder.none,
                              isDense: true,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                  Divider(color: palette.line.withValues(alpha: 0.25), height: 1),
                ],

                // Bcc Field (optional)
                if (_showBcc) ...[
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
                    child: Row(
                      children: [
                        SizedBox(
                          width: 50,
                          child: Text('Bcc:', style: TextStyle(fontSize: 12, color: palette.muted)),
                        ),
                        Expanded(
                          child: TextField(
                            controller: _bccController,
                            style: TextStyle(fontSize: 13, color: palette.text),
                            decoration: const InputDecoration(
                              hintText: 'Bcc recipients',
                              border: InputBorder.none,
                              isDense: true,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                  Divider(color: palette.line.withValues(alpha: 0.25), height: 1),
                ],

                // Subject Field
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
                  child: Row(
                    children: [
                      SizedBox(
                        width: 50,
                        child: Text(
                          'Subject:',
                          style: TextStyle(fontSize: 12, color: palette.muted, fontWeight: FontWeight.w500),
                        ),
                      ),
                      Expanded(
                        child: TextField(
                          controller: _subjectController,
                          style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: palette.text),
                          decoration: InputDecoration(
                            hintText: 'Subject line',
                            hintStyle: TextStyle(fontSize: 12, fontWeight: FontWeight.normal, color: palette.muted.withValues(alpha: 0.6)),
                            border: InputBorder.none,
                            isDense: true,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
                Divider(color: palette.line.withValues(alpha: 0.35), height: 1),

                // Formatting Toolbar
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
                  color: palette.glassContent.withValues(alpha: 0.3),
                  child: Row(
                    children: [
                      _FormatIconButton(icon: Icons.format_bold_rounded, tooltip: 'Bold', onPressed: () {}),
                      _FormatIconButton(icon: Icons.format_italic_rounded, tooltip: 'Italic', onPressed: () {}),
                      _FormatIconButton(icon: Icons.format_underlined_rounded, tooltip: 'Underline', onPressed: () {}),
                      _FormatIconButton(icon: Icons.format_list_bulleted_rounded, tooltip: 'Bullet List', onPressed: () {}),
                      _FormatIconButton(icon: Icons.format_list_numbered_rounded, tooltip: 'Numbered List', onPressed: () {}),
                      _FormatIconButton(icon: Icons.link_rounded, tooltip: 'Insert Link', onPressed: () {}),
                      const Spacer(),
                      _FormatIconButton(
                        icon: Icons.attach_file_rounded,
                        tooltip: 'Attach file',
                        onPressed: _pickAttachment,
                      ),
                    ],
                  ),
                ),
                Divider(color: palette.line.withValues(alpha: 0.25), height: 1),

                // Attachments Chips Tray (if any)
                if (_attachments.isNotEmpty)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
                    color: palette.surface.withValues(alpha: 0.5),
                    child: Wrap(
                      spacing: 8,
                      children: _attachments.map((att) {
                        return Chip(
                          backgroundColor: palette.glassTint,
                          avatar: Icon(Icons.description_outlined, size: 14, color: palette.accent),
                          label: Text(att.fileName, style: TextStyle(fontSize: 11, color: palette.text)),
                          deleteIcon: const Icon(Icons.close, size: 14),
                          onDeleted: () {
                            setState(() => _attachments.remove(att));
                          },
                        );
                      }).toList(),
                    ),
                  ),

                // Body Text Area
                Expanded(
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                    child: TextField(
                      controller: _bodyController,
                      maxLines: null,
                      expands: true,
                      textAlignVertical: TextAlignVertical.top,
                      style: TextStyle(fontSize: 13, height: 1.5, color: palette.text),
                      decoration: InputDecoration(
                        hintText: 'Compose your email here…',
                        hintStyle: TextStyle(fontSize: 13, color: palette.muted.withValues(alpha: 0.6)),
                        border: InputBorder.none,
                      ),
                    ),
                  ),
                ),

                Divider(color: palette.line.withValues(alpha: 0.35), height: 1),

                // Bottom Action Buttons
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                  decoration: BoxDecoration(
                    color: palette.glassContent,
                    borderRadius: const BorderRadius.vertical(bottom: Radius.circular(20)),
                  ),
                  child: Row(
                    children: [
                      // Send Primary Button
                      CelestialButton(
                        label: 'Send',
                        icon: const Icon(Icons.send_rounded, size: 14, color: Colors.white),
                        style: CelestialButtonStyle.primary,
                        onPressed: _handleSend,
                      ),
                      const SizedBox(width: 8),

                      // Save Draft
                      CelestialButton(
                        label: 'Save draft',
                        icon: const Icon(Icons.save_outlined, size: 14),
                        style: CelestialButtonStyle.glass,
                        onPressed: () async {
                          final toList = _toController.text.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
                          final ccList = _ccController.text.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
                          final bccList = _bccController.text.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
                          await ref.read(mailProvider.notifier).saveDraft(
                            accountId: _selectedAccountId,
                            to: toList,
                            cc: ccList,
                            bcc: bccList,
                            subject: _subjectController.text.trim(),
                            bodyText: _bodyController.text,
                          );
                          if (context.mounted) {
                            ScaffoldMessenger.of(context).showSnackBar(
                              const SnackBar(content: Text('Draft saved locally to SQLite')),
                            );
                            ref.read(mailProvider.notifier).setComposeOpen(false);
                          }
                        },
                      ),

                      const Spacer(),

                      // Discard Button
                      CelestialButton(
                        label: 'Discard',
                        icon: const Icon(Icons.delete_outline_rounded, size: 14, color: Colors.white),
                        style: CelestialButtonStyle.danger,
                        onPressed: () {
                          ref.read(mailProvider.notifier).setComposeOpen(false);
                        },
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
          ),
          ),
        ),
      ),
    );
  }
}

class _FormatIconButton extends StatelessWidget {
  final IconData icon;
  final String tooltip;
  final VoidCallback onPressed;

  const _FormatIconButton({
    required this.icon,
    required this.tooltip,
    required this.onPressed,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Tooltip(
      message: tooltip,
      child: IconButton(
        icon: Icon(icon, size: 16, color: palette.muted),
        onPressed: onPressed,
        visualDensity: VisualDensity.compact,
        padding: const EdgeInsets.all(4),
        constraints: const BoxConstraints(),
      ),
    );
  }
}
