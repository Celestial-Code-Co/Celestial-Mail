class EmailAttachment {
  final String id;
  final String fileName;
  final int fileSizeBytes;
  final String mimeType;
  final String? localPath;
  final bool isInline;

  const EmailAttachment({
    required this.id,
    required this.fileName,
    required this.fileSizeBytes,
    required this.mimeType,
    this.localPath,
    this.isInline = false,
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
  });

  bool get hasAttachments => attachments.isNotEmpty;

  EmailMessage copyWith({
    bool? isRead,
    bool? isStarred,
    bool? isImportant,
    bool? isDraft,
    List<String>? tagIds,
    String? folderId,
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
    );
  }
}
