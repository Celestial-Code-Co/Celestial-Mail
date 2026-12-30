import 'dart:io';
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import '../../../core/models/email_message.dart';
import '../../../core/rust/native_mail_service.dart';
import '../../../core/theme/celestial_colors.dart';
import '../../../core/theme/celestial_motion.dart';
import '../../../core/widgets/celestial_popup.dart';

/// Reusable attachment card component for the reading view and compose previews.
class CelestialAttachmentCard extends StatefulWidget {
  final EmailAttachment attachment;
  final VoidCallback? onSaveAs;
  final VoidCallback? onCopyFile;

  const CelestialAttachmentCard({
    super.key,
    required this.attachment,
    this.onSaveAs,
    this.onCopyFile,
  });

  @override
  State<CelestialAttachmentCard> createState() =>
      _CelestialAttachmentCardState();
}

class _CelestialAttachmentCardState extends State<CelestialAttachmentCard> {
  bool _isHovered = false;

  bool _isImageAttachment(EmailAttachment att) {
    final mime = att.mimeType.toLowerCase();
    final lower = att.fileName.toLowerCase();
    return mime.startsWith('image/') ||
        lower.endsWith('.jpg') ||
        lower.endsWith('.jpeg') ||
        lower.endsWith('.png') ||
        lower.endsWith('.gif') ||
        lower.endsWith('.webp');
  }

  Future<({int width, int height})?> _readImageDimensions(File file) async {
    try {
      final bytes = await file.readAsBytes();
      final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
      final descriptor = await ui.ImageDescriptor.encoded(buffer);
      final w = descriptor.width;
      final h = descriptor.height;
      descriptor.dispose();
      buffer.dispose();
      return (width: w, height: h);
    } catch (_) {
      return null;
    }
  }

  Future<void> _handleAttachmentTap(
    BuildContext context,
    EmailAttachment att,
  ) async {
    final path = att.localPath;
    if (path != null && path.isNotEmpty && await File(path).exists()) {
      if (_isImageAttachment(att) && context.mounted) {
        final palette = CelestialThemePalette.of(context);
        final file = File(path);
        final dimsFuture = _readImageDimensions(file);
        await showDialog<void>(
          context: context,
          barrierColor: Colors.black.withValues(alpha: 0.72),
          builder: (ctx) => Dialog(
            backgroundColor: palette.content,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(14),
              side: BorderSide(color: palette.border),
            ),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 880, maxHeight: 700),
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                att.fileName,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(
                                  color: palette.text,
                                  fontWeight: FontWeight.w600,
                                  fontSize: 13.5,
                                ),
                              ),
                              FutureBuilder<({int width, int height})?>(
                                future: dimsFuture,
                                builder: (_, snap) {
                                  final dims = snap.data;
                                  final meta = [
                                    att.formattedSize,
                                    att.mimeType,
                                    if (dims != null)
                                      '${dims.width} × ${dims.height} px',
                                  ].join(' · ');
                                  return Text(
                                    meta,
                                    style: TextStyle(
                                      color: palette.muted,
                                      fontSize: 11.2,
                                    ),
                                  );
                                },
                              ),
                            ],
                          ),
                        ),
                        const SizedBox(width: 8),
                        OutlinedButton.icon(
                          onPressed: () {
                            Navigator.pop(ctx);
                            widget.onSaveAs?.call();
                          },
                          icon: const Icon(Icons.download_outlined, size: 15),
                          label: const Text('Save original…'),
                        ),
                        const SizedBox(width: 4),
                        IconButton(
                          icon: Icon(Icons.close, color: palette.muted),
                          onPressed: () => Navigator.pop(ctx),
                        ),
                      ],
                    ),
                    const SizedBox(height: 12),
                    Flexible(
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(10),
                        child: ColoredBox(
                          color: palette.isAmoled
                              ? const Color(0xFF000000)
                              : palette.soft,
                          child: InteractiveViewer(
                            minScale: 0.5,
                            maxScale: 5.0,
                            child: Image.file(
                              file,
                              fit: BoxFit.contain,
                              filterQuality: FilterQuality.high,
                              errorBuilder: (_, _, _) => Padding(
                                padding: const EdgeInsets.all(24),
                                child: Column(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Icon(
                                      Icons.broken_image_outlined,
                                      size: 48,
                                      color: palette.muted,
                                    ),
                                    const SizedBox(height: 8),
                                    Text(
                                      'Image file could not be decoded or is corrupted.',
                                      style: TextStyle(color: palette.muted),
                                    ),
                                  ],
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
        return;
      }
      final opened = await NativeMailService.instance.openLocalFile(path);
      if (!opened && context.mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open ${att.fileName}')),
        );
      }
      return;
    }
    if (context.mounted) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            'Attachment "${att.fileName}" has not been downloaded to disk yet. Re-sync folder to fetch it.',
          ),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    final att = widget.attachment;
    final isZip = att.fileName.toLowerCase().endsWith('.zip');
    final isAvailable = att.localPath != null && att.localPath!.isNotEmpty;

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _isHovered = true),
      onExit: (_) => setState(() => _isHovered = false),
      child: GestureDetector(
        onTap: () => _handleAttachmentTap(context, att),
        onSecondaryTapDown: (details) async {
          final action = await showCelestialContextMenu<String>(
            context: context,
            position: details.globalPosition,
            items: const [
              CelestialMenuItem(
                value: 'open',
                label: 'Open',
                icon: Icons.open_in_new_rounded,
              ),
              CelestialMenuItem(
                value: 'save',
                label: 'Save original as…',
                icon: Icons.download_outlined,
              ),
              CelestialMenuItem(
                value: 'copy',
                label: 'Copy file to clipboard',
                icon: Icons.copy_rounded,
              ),
            ],
          );
          if (action == 'open' && context.mounted) {
            await _handleAttachmentTap(context, att);
          } else if (action == 'save') {
            widget.onSaveAs?.call();
          } else if (action == 'copy') {
            widget.onCopyFile?.call();
          }
        },
        child: Tooltip(
          message: isAvailable
              ? 'Open ${att.fileName}'
              : 'Not yet saved locally',
          child: AnimatedContainer(
            duration: CelestialMotion.resolve(context, CelestialMotion.fast),
            curve: CelestialMotion.enter,
            width: 248,
            padding: const EdgeInsets.all(11),
            decoration: BoxDecoration(
              color: palette.attachment,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(
                color: _isHovered
                    ? palette.accent.withValues(alpha: 0.5)
                    : palette.attachmentBorder,
                width: 1.0,
              ),
            ),
            child: Row(
              children: [
                Container(
                  width: 36,
                  height: 36,
                  decoration: BoxDecoration(
                    color: palette.selectedCard,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  clipBehavior: Clip.antiAlias,
                  alignment: Alignment.center,
                  child: (_isImageAttachment(att) &&
                          isAvailable &&
                          File(att.localPath!).existsSync())
                      ? Image.file(
                          File(att.localPath!),
                          width: 36,
                          height: 36,
                          cacheWidth: 108,
                          fit: BoxFit.cover,
                          filterQuality: FilterQuality.medium,
                          errorBuilder: (_, _, _) => Icon(
                            Icons.broken_image_outlined,
                            size: 19,
                            color: palette.muted,
                          ),
                        )
                      : Icon(
                          isZip
                              ? Icons.folder_zip_outlined
                              : _isImageAttachment(att)
                              ? Icons.image_outlined
                              : Icons.description_outlined,
                          size: 19,
                          color: palette.accent,
                        ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        att.fileName,
                        style: TextStyle(
                          color: palette.text,
                          fontSize: 12.5,
                          fontWeight: FontWeight.w600,
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                      const SizedBox(height: 2),
                      Text(
                        isAvailable
                            ? '${att.formattedSize} · Saved'
                            : att.formattedSize,
                        style: TextStyle(color: palette.muted, fontSize: 11),
                      ),
                    ],
                  ),
                ),
                Icon(
                  isAvailable
                      ? Icons.open_in_new_rounded
                      : Icons.download_outlined,
                  size: 15,
                  color: palette.muted,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
