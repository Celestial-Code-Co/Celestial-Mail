import 'package:flutter/material.dart';

import '../models/email_account.dart';
import '../models/email_folder.dart';
import '../models/email_tag.dart';
import '../models/email_message.dart';
import '../models/calendar_event.dart';
import '../models/task_item.dart';

/// Explicit demonstration dataset ONLY available when compiled with
/// `--dart-define=CELESTIAL_DEMO_MODE=true`. Never enabled in production.
const bool kEnableDemoMode = bool.fromEnvironment('CELESTIAL_DEMO_MODE', defaultValue: false);

class SampleMailData {
  static final List<EmailAccount> accounts = [
    const EmailAccount(
      id: 'acc_northstar',
      displayName: 'Northstar Studio',
      emailAddress: 'alex@northstar.studio',
      providerType: ProviderType.microsoft365,
      authMode: AuthMode.oauth2,
      isDefault: true,
      unreadCount: 12,
    ),
    const EmailAccount(
      id: 'acc_gmail',
      displayName: 'Personal · Gmail',
      emailAddress: 'alex.personal@gmail.com',
      providerType: ProviderType.gmail,
      authMode: AuthMode.oauth2,
      isDefault: false,
      unreadCount: 0,
    ),
  ];

  static final List<EmailFolder> unifiedFolders = [
    const EmailFolder(
      id: 'uf_inbox',
      name: 'Unified Inbox',
      type: FolderType.inbox,
      unreadCount: 12,
      totalCount: 284,
    ),
    const EmailFolder(
      id: 'uf_all',
      name: 'All Mail',
      type: FolderType.allMail,
      unreadCount: 12,
      totalCount: 284,
    ),
    const EmailFolder(
      id: 'uf_unread',
      name: 'Unread',
      type: FolderType.unread,
      unreadCount: 12,
      totalCount: 12,
    ),
    const EmailFolder(
      id: 'uf_starred',
      name: 'Starred',
      type: FolderType.starred,
      unreadCount: 0,
      totalCount: 8,
    ),
    const EmailFolder(
      id: 'uf_important',
      name: 'Important',
      type: FolderType.important,
      unreadCount: 1,
      totalCount: 4,
    ),
    const EmailFolder(
      id: 'uf_sent',
      name: 'Sent',
      type: FolderType.sent,
      unreadCount: 0,
      totalCount: 48,
    ),
    const EmailFolder(
      id: 'uf_drafts',
      name: 'Drafts',
      type: FolderType.drafts,
      unreadCount: 0,
      totalCount: 3,
    ),
    const EmailFolder(
      id: 'uf_archive',
      name: 'Archive',
      type: FolderType.archive,
      unreadCount: 0,
      totalCount: 195,
    ),
    const EmailFolder(
      id: 'uf_scheduled',
      name: 'Scheduled',
      type: FolderType.scheduled,
      unreadCount: 0,
      totalCount: 2,
    ),
    const EmailFolder(
      id: 'uf_trash',
      name: 'Trash',
      type: FolderType.trash,
      unreadCount: 0,
      totalCount: 6,
    ),
    const EmailFolder(
      id: 'uf_spam',
      name: 'Spam',
      type: FolderType.spam,
      unreadCount: 0,
      totalCount: 0,
    ),
  ];

  static final List<EmailFolder> customFolders = [
    const EmailFolder(
      id: 'cf_engineering',
      name: 'Engineering',
      type: FolderType.custom,
      unreadCount: 2,
      totalCount: 28,
    ),
    const EmailFolder(
      id: 'cf_handoff',
      name: 'Handoff Assets',
      type: FolderType.custom,
      unreadCount: 1,
      totalCount: 14,
    ),
  ];

  static final List<EmailTag> tags = [
    const EmailTag(
      id: 'tag_work',
      name: 'Work',
      color: Color(0xFF3B82F6), // Blue
    ),
    const EmailTag(
      id: 'tag_design',
      name: 'Design',
      color: Color(0xFF14B8A6), // Teal
    ),
    const EmailTag(
      id: 'tag_personal',
      name: 'Personal',
      color: Color(0xFFA855F7), // Purple
    ),
  ];

  static final List<EmailMessage> sampleMessages = [
    EmailMessage(
      id: 'msg_maya',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Maya Chen',
      senderAddress: 'maya@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Northstar brand — ready for handoff',
      snippet: 'The final assets are ready. One last look...',
      bodyText: '''Hi Alex,

The final Northstar brand assets are ready for handoff. Thank you for all the thoughtful feedback over the last few weeks.

I've attached the updated brand guidelines and the asset library. The package includes the refined color palette, the icon set, and both light and dark application treatments.

Could you take one last look at the accessibility notes on page 12 before we share this with engineering on Friday?

Thanks,
Maya''',
      timestamp: DateTime(2026, 11, 24, 10, 42),
      isRead: false,
      isStarred: false,
      isImportant: true,
      tagIds: const ['tag_work', 'tag_design'],
      attachments: const [
        EmailAttachment(
          id: 'att_guidelines',
          fileName: 'Brand guidelines.pdf',
          fileSizeBytes: 2400000,
          mimeType: 'application/pdf',
        ),
        EmailAttachment(
          id: 'att_assets',
          fileName: 'Northstar assets.zip',
          fileSizeBytes: 6000000,
          mimeType: 'application/zip',
        ),
      ],
      hasExternalImages: true,
    ),
    EmailMessage(
      id: 'msg_jordan',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Jordan Lee',
      senderAddress: 'jordan.lee@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Re: Launch checklist for Friday',
      snippet: "Looks good! I've updated the release notes.",
      bodyText: '''Hey Alex,

Looks good! I've updated the release notes and double checked the staging environments.

Let me know if there are any pending tasks before tomorrow's deploy freeze.

Best,
Jordan''',
      timestamp: DateTime(2026, 11, 24, 10, 18),
      isRead: false,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_work'],
      attachments: const [],
      hasExternalImages: false,
    ),
    EmailMessage(
      id: 'msg_figma',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Figma',
      senderAddress: 'digest@figma.com',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Your weekly design digest',
      snippet: 'A little inspiration for the week ahead.',
      bodyText: '''Hi Alex,

Here are the top trending community files, plugins, and articles for your design team this week.

Explore the latest component systems and Windows 11 Fluent UI kits.

The Figma Team''',
      timestamp: DateTime(2026, 11, 24, 9, 54),
      isRead: false,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_design'],
      attachments: const [],
      hasExternalImages: true,
    ),
    EmailMessage(
      id: 'msg_sam',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Sam Patel',
      senderAddress: 'sam.patel@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: "Tomorrow's design review",
      snippet: "I've added the agenda and meeting link.",
      bodyText: '''Hi Alex,

I've added the agenda and meeting link for tomorrow's 11:00 AM design review.

We'll be walking through the dark mode contrast tokens and desktop glass treatments.

See you tomorrow,
Sam''',
      timestamp: DateTime(2026, 11, 24, 9, 30),
      isRead: true,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_work'],
      attachments: const [
        EmailAttachment(
          id: 'att_agenda',
          fileName: 'Design_Review_Agenda.pdf',
          fileSizeBytes: 320000,
          mimeType: 'application/pdf',
        ),
      ],
      hasExternalImages: false,
    ),
    EmailMessage(
      id: 'msg_github',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'GitHub',
      senderAddress: 'notifications@github.com',
      toRecipients: const ['alex@northstar.studio'],
      subject: '[celestial/mail] Release v0.8.2',
      snippet: 'All checks passed. The build is ready.',
      bodyText: '''Repository: celestial/mail
Release: v0.8.2 (Windows x64 Native)

All CI verification checks have succeeded:
- Dart analyze: 0 issues
- Flutter Windows build: Succeeded
- SQLite database migrations: Up to date

View release artifacts on GitHub.''',
      timestamp: DateTime(2026, 11, 24, 8, 46),
      isRead: true,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_work'],
      attachments: const [],
      hasExternalImages: false,
    ),
    EmailMessage(
      id: 'msg_emma',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Emma Taylor',
      senderAddress: 'emma.taylor@northstar.studio',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'A few thoughts on the new icons',
      snippet: 'The softer corners feel more at home.',
      bodyText: '''Hi Alex,

I reviewed the revised desktop icons. The softer corners feel much more at home with Windows 11 aesthetics.

Looking forward to testing the final build.

Cheers,
Emma''',
      timestamp: DateTime(2026, 11, 23, 16, 20),
      isRead: true,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_design'],
      attachments: const [],
      hasExternalImages: false,
    ),
    EmailMessage(
      id: 'msg_notion',
      accountId: 'acc_northstar',
      folderId: 'uf_inbox',
      senderName: 'Notion',
      senderAddress: 'team@m.notion.so',
      toRecipients: const ['alex@northstar.studio'],
      subject: 'Your workspace, all caught up',
      snippet: "Here's what changed in Northstar Studio.",
      bodyText: '''Hi Alex,

Here is your daily activity digest for Northstar Studio workspace. 4 pages were updated and 2 new comments were added to the product roadmap.

Have a productive day!''',
      timestamp: DateTime(2026, 11, 23, 14, 10),
      isRead: true,
      isStarred: false,
      isImportant: false,
      tagIds: const ['tag_work'],
      attachments: const [],
      hasExternalImages: false,
    ),
  ];

  static final List<CalendarEvent> sampleEvents = [
    CalendarEvent(
      id: 'evt_sync',
      calendarId: 'cal_work',
      title: 'Product sync',
      location: 'Virtual Sync',
      startTime: DateTime(2026, 11, 24, 10, 0),
      endTime: DateTime(2026, 11, 24, 11, 0),
      organizer: 'Maya Chen',
      attendees: const ['alex@northstar.studio', 'maya@northstar.studio'],
      color: const Color(0xFF3B82F6),
    ),
    CalendarEvent(
      id: 'evt_review',
      calendarId: 'cal_work',
      title: 'Design review',
      location: 'Design Room 3 / Microsoft Teams',
      startTime: DateTime(2026, 11, 24, 11, 0),
      endTime: DateTime(2026, 11, 24, 12, 0),
      organizer: 'Sam Patel',
      attendees: const ['alex@northstar.studio', 'sam.patel@northstar.studio'],
      color: const Color(0xFF14B8A6),
    ),
    CalendarEvent(
      id: 'evt_access',
      calendarId: 'cal_work',
      title: 'Accessibility check',
      location: 'Lab 2',
      startTime: DateTime(2026, 11, 24, 14, 0),
      endTime: DateTime(2026, 11, 24, 14, 30),
      organizer: 'Alex Morgan',
      attendees: const ['alex@northstar.studio'],
      color: const Color(0xFF3B82F6),
    ),
    CalendarEvent(
      id: 'evt_checkin',
      calendarId: 'cal_work',
      title: 'Team check-in',
      location: 'Main Hall',
      startTime: DateTime(2026, 11, 24, 16, 0),
      endTime: DateTime(2026, 11, 24, 16, 30),
      organizer: 'Jordan Lee',
      attendees: const ['alex@northstar.studio', 'jordan.lee@northstar.studio'],
      color: const Color(0xFF3B82F6),
    ),
    CalendarEvent(
      id: 'evt_handoff',
      calendarId: 'cal_work',
      title: 'Brand handoff',
      location: 'Engineering Review',
      startTime: DateTime(2026, 11, 25, 14, 0),
      endTime: DateTime(2026, 11, 25, 15, 0),
      organizer: 'Maya Chen',
      attendees: const ['alex@northstar.studio', 'maya@northstar.studio'],
      color: const Color(0xFF14B8A6),
    ),
    CalendarEvent(
      id: 'evt_launch',
      calendarId: 'cal_work',
      title: 'Launch review',
      location: 'Northstar Boardroom',
      startTime: DateTime(2026, 11, 27, 10, 0),
      endTime: DateTime(2026, 11, 27, 11, 0),
      organizer: 'Jordan Lee',
      attendees: const ['alex@northstar.studio', 'jordan.lee@northstar.studio'],
      color: const Color(0xFF3B82F6),
    ),
  ];

  static final List<TaskItem> sampleTasks = [
    TaskItem(
      id: 'tsk_handoff',
      listId: 'tl_northstar',
      title: 'Finalize the Northstar handoff',
      notes: '''The handoff package should include:

• Updated brand guidelines
• Light and dark color tokens
• Windows desktop icon exports
• Contrast and focus guidance

Use the latest assets from Maya's email.''',
      dueDate: DateTime(2026, 11, 24, 14, 0),
      priority: TaskPriority.high,
      isCompleted: false,
    ),
    TaskItem(
      id: 'tsk_tokens',
      listId: 'tl_northstar',
      title: 'Export final brand assets',
      notes: 'PNG and SVG format exports for 100%, 150%, 200% DPI scales.',
      dueDate: DateTime(2026, 11, 24, 12, 0),
      priority: TaskPriority.high,
      isCompleted: true,
      completedAt: DateTime(2026, 11, 24, 10, 0),
    ),
    TaskItem(
      id: 'tsk_icons',
      listId: 'tl_northstar',
      title: 'Update icon library',
      notes: 'Align stroke widths and corner radiuses with design specs.',
      dueDate: DateTime(2026, 11, 24, 13, 0),
      priority: TaskPriority.medium,
      isCompleted: true,
      completedAt: DateTime(2026, 11, 24, 10, 30),
    ),
    TaskItem(
      id: 'tsk_accessibility',
      listId: 'tl_northstar',
      title: 'Review accessibility notes',
      notes: 'Check page 12 of brand guidelines for contrast ratio compliance.',
      dueDate: DateTime(2026, 11, 24, 14, 0),
      priority: TaskPriority.high,
      isCompleted: false,
    ),
    TaskItem(
      id: 'tsk_share',
      listId: 'tl_northstar',
      title: 'Share package with engineering',
      notes: 'Create pull request and notify the team.',
      dueDate: DateTime(2026, 11, 24, 16, 0),
      priority: TaskPriority.medium,
      isCompleted: false,
    ),
  ];
}
