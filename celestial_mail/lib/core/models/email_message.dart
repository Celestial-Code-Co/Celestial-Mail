class EmailAttachment {
  final String id;
  final String fileName;
  final int fileSizeBytes;
  final String mimeType;
  final String? localPath;
  final bool isInline;
  final String? contentId;
  final bool isDownloaded;

  const EmailAttachment({
    required this.id,
    required this.fileName,
    required this.fileSizeBytes,
    required this.mimeType,
    this.localPath,
    this.isInline = false,
    this.contentId,
    this.isDownloaded = true,
  });

  String get formattedSize {
    if (fileSizeBytes < 1024) return '$fileSizeBytes B';
    if (fileSizeBytes < 1024 * 1024) {
      return '${(fileSizeBytes / 1024).toStringAsFixed(1)} KB';
    }
    return '${(fileSizeBytes / (1024 * 1024)).toStringAsFixed(1)} MB';
  }
}

class EmailMessage {
  final String id;
  final String accountId;
  final String folderId;
  final String senderName;
  final String senderAddress;
  final List<String> toRecipients;
  final List<String> ccRecipients;
  final List<String> bccRecipients;
  final String subject;
  final String snippet;
  final String bodyText;
  final String? bodyHtml;
  final DateTime timestamp;
  final bool isRead;
  final bool isStarred;
  final bool isImportant;
  final bool isDraft;
  final List<String> tagIds;
  final List<EmailAttachment> attachments;
  final bool hasExternalImages;
  final String category;
  final bool categoryOverridden;
  final bool isPinned;
  final DateTime? snoozedUntil;
  final String? threadId;
  final String? listId;
  final String spamStatus;
  final Map<String, String> inlineCids;

  const EmailMessage({
    required this.id,
    required this.accountId,
    required this.folderId,
    required this.senderName,
    required this.senderAddress,
    required this.toRecipients,
    this.ccRecipients = const [],
    this.bccRecipients = const [],
    required this.subject,
    required this.snippet,
    required this.bodyText,
    this.bodyHtml,
    required this.timestamp,
    this.isRead = false,
    this.isStarred = false,
    this.isImportant = false,
    this.isDraft = false,
    this.tagIds = const [],
    this.attachments = const [],
    this.hasExternalImages = false,
    this.category = 'primary',
    this.categoryOverridden = false,
    this.isPinned = false,
    this.snoozedUntil,
    this.threadId,
    this.listId,
    this.spamStatus = 'clean',
    this.inlineCids = const {},
  });

  bool get hasAttachments => attachments.isNotEmpty;
  bool get isSnoozed =>
      snoozedUntil != null && snoozedUntil!.isAfter(DateTime.now());

  String get normalizedThreadKey {
    if (threadId != null && threadId!.trim().isNotEmpty) {
      return threadId!.trim();
    }
    var s = subject.trim().toLowerCase();
    while (s.startsWith('re:') || s.startsWith('fwd:') || s.startsWith('fw:')) {
      if (s.startsWith('re:')) {
        s = s.substring(3).trim();
      } else if (s.startsWith('fwd:')) {
        s = s.substring(4).trim();
      } else if (s.startsWith('fw:')) {
        s = s.substring(3).trim();
      }
    }
    return s.isEmpty ? id : s;
  }

  EmailMessage copyWith({
    bool? isRead,
    bool? isStarred,
    bool? isImportant,
    bool? isDraft,
    List<String>? tagIds,
    String? folderId,
    String? category,
    bool? categoryOverridden,
    bool? isPinned,
    DateTime? Function()? snoozedUntil,
    String? threadId,
    String? listId,
    String? spamStatus,
    Map<String, String>? inlineCids,
  }) {
    return EmailMessage(
      id: id,
      accountId: accountId,
      folderId: folderId ?? this.folderId,
      senderName: senderName,
      senderAddress: senderAddress,
      toRecipients: toRecipients,
      ccRecipients: ccRecipients,
      bccRecipients: bccRecipients,
      subject: subject,
      snippet: snippet,
      bodyText: bodyText,
      bodyHtml: bodyHtml,
      timestamp: timestamp,
      isRead: isRead ?? this.isRead,
      isStarred: isStarred ?? this.isStarred,
      isImportant: isImportant ?? this.isImportant,
      isDraft: isDraft ?? this.isDraft,
      tagIds: tagIds ?? this.tagIds,
      attachments: attachments,
      hasExternalImages: hasExternalImages,
      category: category ?? this.category,
      categoryOverridden: categoryOverridden ?? this.categoryOverridden,
      isPinned: isPinned ?? this.isPinned,
      snoozedUntil: snoozedUntil != null ? snoozedUntil() : this.snoozedUntil,
      threadId: threadId ?? this.threadId,
      listId: listId ?? this.listId,
      spamStatus: spamStatus ?? this.spamStatus,
      inlineCids: inlineCids ?? this.inlineCids,
    );
  }
}
