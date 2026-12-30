import 'package:material_ui/material_ui.dart';

enum FolderType {
  inbox,
  allMail,
  unread,
  starred,
  important,
  sent,
  drafts,
  archive,
  scheduled,
  trash,
  spam,
  custom,
}

class EmailFolder {
  final String id;
  final String name;
  final FolderType type;
  final String? accountId; // null if unified
  final String? parentId;
  final bool isFavorite;
  final bool isLocalOnly;
  final int sortOrder;
  final int unreadCount;
  final int totalCount;
  final IconData? customIcon;

  const EmailFolder({
    required this.id,
    required this.name,
    required this.type,
    this.accountId,
    this.parentId,
    this.isFavorite = false,
    this.isLocalOnly = false,
    this.sortOrder = 0,
    this.unreadCount = 0,
    this.totalCount = 0,
    this.customIcon,
  });

  bool get isUnified => accountId == null;

  static List<EmailFolder> defaultUnifiedFolders() {
    return const [
      EmailFolder(id: 'uf_inbox', name: 'Inbox', type: FolderType.inbox),
      EmailFolder(id: 'uf_starred', name: 'Starred', type: FolderType.starred),
      EmailFolder(id: 'uf_sent', name: 'Sent', type: FolderType.sent),
      EmailFolder(id: 'uf_drafts', name: 'Drafts', type: FolderType.drafts),
      EmailFolder(id: 'uf_archive', name: 'Archive', type: FolderType.archive),
      EmailFolder(id: 'uf_trash', name: 'Trash', type: FolderType.trash),
    ];
  }

  IconData get icon {
    if (customIcon != null) return customIcon!;
    switch (type) {
      case FolderType.inbox:
        return Icons.inbox_rounded;
      case FolderType.allMail:
        return Icons.mail_outline_rounded;
      case FolderType.unread:
        return Icons.mark_email_unread_outlined;
      case FolderType.starred:
        return Icons.star_border_rounded;
      case FolderType.important:
        return Icons.label_important_outline_rounded;
      case FolderType.sent:
        return Icons.send_outlined;
      case FolderType.drafts:
        return Icons.drafts_outlined;
      case FolderType.archive:
        return Icons.archive_outlined;
      case FolderType.scheduled:
        return Icons.schedule_rounded;
      case FolderType.trash:
        return Icons.delete_outline_rounded;
      case FolderType.spam:
        return Icons.report_gmailerrorred_rounded;
      case FolderType.custom:
        return Icons.folder_outlined;
    }
  }
}
