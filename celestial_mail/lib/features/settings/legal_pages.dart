import 'package:material_ui/material_ui.dart';

import '../../core/theme/celestial_colors.dart';

class LegalSection {
  final String heading;
  final String body;

  const LegalSection({required this.heading, required this.body});
}

/// Reusable, offline-first legal document page styled with Celestial Mail's
/// theme palette and responsive layout for desktop and web viewports.
class LegalDocumentPage extends StatelessWidget {
  final String title;
  final String subtitle;
  final List<LegalSection> sections;

  const LegalDocumentPage({
    super.key,
    required this.title,
    required this.subtitle,
    required this.sections,
  });

  @override
  Widget build(BuildContext context) {
    final palette = CelestialThemePalette.of(context);
    return Scaffold(
      backgroundColor: palette.content,
      appBar: AppBar(
        backgroundColor: palette.surface,
        foregroundColor: palette.text,
        elevation: 0,
        scrolledUnderElevation: 0,
        leading: IconButton(
          icon: const Icon(Icons.arrow_back_rounded),
          tooltip: 'Back',
          onPressed: () => Navigator.of(context).pop(),
        ),
        title: Text(
          title,
          style: TextStyle(
            color: palette.text,
            fontSize: 16,
            fontWeight: FontWeight.w700,
          ),
        ),
        bottom: PreferredSize(
          preferredSize: const Size.fromHeight(1),
          child: Divider(height: 1, color: palette.border),
        ),
      ),
      body: LayoutBuilder(
        builder: (context, constraints) {
          final horizontalPadding = constraints.maxWidth > 720 ? 32.0 : 18.0;
          return SingleChildScrollView(
            padding: EdgeInsets.symmetric(
              horizontal: horizontalPadding,
              vertical: 24,
            ),
            child: Center(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 780),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(16),
                      decoration: BoxDecoration(
                        color: palette.soft,
                        border: Border.all(color: palette.border),
                        borderRadius: BorderRadius.circular(12),
                      ),
                      child: Row(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Icon(
                            Icons.verified_user_outlined,
                            size: 20,
                            color: palette.accent,
                          ),
                          const SizedBox(width: 12),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  'CELESTIAL MAIL · CELESTIAL CODE CO.',
                                  style: TextStyle(
                                    color: palette.accent,
                                    fontSize: 10.5,
                                    fontWeight: FontWeight.w700,
                                    letterSpacing: 0.8,
                                  ),
                                ),
                                const SizedBox(height: 6),
                                SelectableText(
                                  subtitle,
                                  style: TextStyle(
                                    color: palette.textSecondary,
                                    fontSize: 13,
                                    height: 1.5,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 24),
                    for (var i = 0; i < sections.length; i++) ...[
                      Semantics(
                        header: true,
                        child: Text(
                          '${i + 1}. ${sections[i].heading}',
                          style: TextStyle(
                            color: palette.text,
                            fontSize: 14.5,
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                      ),
                      const SizedBox(height: 6),
                      SelectableText(
                        sections[i].body,
                        style: TextStyle(
                          color: palette.textSecondary,
                          fontSize: 13,
                          height: 1.55,
                        ),
                      ),
                      if (i < sections.length - 1) const SizedBox(height: 18),
                    ],
                  ],
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}

class PrivacyPolicyPage extends StatelessWidget {
  final String storageRoot;

  const PrivacyPolicyPage({super.key, required this.storageRoot});

  @override
  Widget build(BuildContext context) {
    return LegalDocumentPage(
      title: 'Privacy Policy',
      subtitle:
          'How Celestial Mail stores and protects your information locally on your device, and when user-initiated features communicate with external email providers or servers.',
      sections: [
        LegalSection(
          heading: 'Local-first data storage',
          body:
              'Celestial Mail is designed as a local-first desktop email client. Depending on the features you use, account configuration, mail headers and message bodies, folder state, attachment metadata, contacts, calendars and events, tasks, mail rules, application settings, and synchronization diagnostics are stored on your device in a local SQLite database at $storageRoot and encrypted .cst containers. By default, this folder is placed in a CELESTIAL Mail subfolder of Documents, or in a custom folder you select. Celestial Mail does not encrypt the live SQLite working database itself, while .cst stores are encrypted at rest.',
        ),
        const LegalSection(
          heading: 'Credential handling and Windows DPAPI',
          body:
              'Account passwords, App Passwords, and OAuth tokens are stored separately from the mail database in Windows Credential Manager, which protects credentials using Windows Data Protection API (DPAPI). Settings exports contain preferences and non-secret account configuration only; they never include passwords or OAuth tokens.',
        ),
        const LegalSection(
          heading: 'Analytics and telemetry',
          body:
              'Celestial Code Co. does not collect analytics, usage telemetry, advertising data, or crash telemetry from Celestial Mail. Synchronization metrics displayed inside the application are computed and stored locally on your device.',
        ),
        const LegalSection(
          heading: 'Third-party email providers',
          body:
              'External email providers—such as Microsoft Outlook, Microsoft 365, Yahoo Mail, Apple iCloud, Gmail (via manual IMAP, POP3, and SMTP), and other mail services—independently process your emails, authentication, and account information under their own privacy policies and terms. Celestial Mail stores your local copy on your device; it does not control how external providers or message recipients handle data on their servers.',
        ),
        const LegalSection(
          heading: 'Email synchronization',
          body:
              'When you connect an account, synchronize folders, or send a message, Celestial Mail communicates directly with your configured mail server using IMAP, POP3, SMTP, or supported Microsoft Graph and Apple CardDAV/CalDAV paths. Local synchronization history (account name, email address, message counts, timing, status, and error details) is saved in the local database to display sync status and diagnostics.',
        ),
        const LegalSection(
          heading: 'Attachments',
          body:
              'Downloaded email attachments are saved locally inside the application’s managed storage directory on your device. Attachments you send are transmitted directly to your configured SMTP server or provider API for delivery to your chosen recipients.',
        ),
        const LegalSection(
          heading: 'Remote images and externally hosted content',
          body:
              'Privacy settings allow you to block remote images and known tracking pixels. If you choose to load remote images in a message, your device sends a request to the external image host, which may receive network information such as your IP address and the time the message was opened.',
        ),
        const LegalSection(
          heading: 'Server autodiscovery and optional network tests',
          body:
              'For email domains without a built-in server preset, using auto-detect may query standard autoconfig endpoints on the email domain and Mozilla’s Thunderbird ISPDB service; an initial domain autoconfig request may include the email address you entered. You can always configure server hosts and ports manually without using autodiscovery. If you run a speed test, the configured test endpoint receives a test request.',
        ),
        const LegalSection(
          heading: 'Data backup, restoration, and user control',
          body:
              'You can export and validate encrypted .cst stores and SQLite database backups, change your local storage folder, or use "Reset all local data" in Settings to remove connected accounts, saved credentials, local database data, attachments, downloads, imports, exports, backups, and app settings managed by the reset flow. Uninstalling Celestial Mail or resetting local data does not automatically delete emails or accounts stored with your email provider, nor does it delete files you moved outside the managed storage folder.',
        ),
        const LegalSection(
          heading: 'Policy updates',
          body:
              'Celestial Code Co. may update this Privacy Policy as Celestial Mail evolves. Updated versions are distributed with application releases and remain available offline within the application.',
        ),
        const LegalSection(
          heading: 'Contact information and privacy inquiries',
          body:
              'For privacy questions or inquiries regarding Celestial Mail, please contact Celestial Code Co. through the official distribution channel or support contact published with your release.',
        ),
      ],
    );
  }
}

class TermsAndConditionsPage extends StatelessWidget {
  const TermsAndConditionsPage({super.key});

  @override
  Widget build(BuildContext context) {
    return const LegalDocumentPage(
      title: 'Terms & Conditions',
      subtitle:
          'Terms governing your use of the Celestial Mail desktop application.',
      sections: [
        LegalSection(
          heading: 'Acceptance of terms',
          body:
              'By installing, accessing, or using Celestial Mail, you agree to be bound by these Terms & Conditions. If you do not agree to these terms, do not install or use the application.',
        ),
        LegalSection(
          heading: 'Description of Celestial Mail',
          body:
              'Celestial Mail is a local-first desktop email client developed by Celestial Code Co. that connects directly to user-configured email accounts over standard mail protocols (IMAP, POP3, SMTP) and supported provider integrations.',
        ),
        LegalSection(
          heading: 'User responsibilities',
          body:
              'You are responsible for configuring your email accounts and server settings accurately, verifying recipients, message content, and attachments before sending, and maintaining independent backups of important messages and files.',
        ),
        LegalSection(
          heading: 'Email account ownership and authorization',
          body:
              'You may connect only email, calendar, and contact accounts that you own or are explicitly authorized to access. You must comply with all terms, policies, and permission settings of your email providers.',
        ),
        LegalSection(
          heading: 'Third-party email providers',
          body:
              'Mail delivery, remote mailbox storage, OAuth 2.0 authentication, and App Password mechanisms are operated by third-party email providers under their own terms and privacy policies. Celestial Code Co. is not responsible for third-party service outages, API or protocol changes, or provider account restrictions.',
        ),
        LegalSection(
          heading: 'Local storage and data management',
          body:
              'Celestial Mail stores working messages, attachments, settings, and diagnostics locally in an unencrypted SQLite database and encrypted .cst archive containers. Account credentials are stored in Windows Credential Manager (DPAPI). Resetting local data removes app-managed local storage and credentials only; it does not delete data held by email providers, recipients, or files moved outside the managed folder.',
        ),
        LegalSection(
          heading: 'Acceptable use',
          body:
              'You agree not to use Celestial Mail for unlawful purposes, unsolicited bulk messaging (spam), phishing, malware distribution, unauthorized access to accounts or networks, or any activity that violates applicable laws or third-party provider policies.',
        ),
        LegalSection(
          heading: 'Intellectual property',
          body:
              'Celestial Mail and its original code, design, and branding are the property of Celestial Code Co. Third-party open-source components included in the application are licensed under their respective licenses, which can be reviewed via "Open-source licenses" in the About section.',
        ),
        LegalSection(
          heading: 'Software updates and availability',
          body:
              'Celestial Code Co. may provide updates, fixes, or changes to Celestial Mail over time. Specific features and provider integrations may vary depending on build configuration and third-party platform requirements.',
        ),
        LegalSection(
          heading: 'Security responsibilities',
          body:
              'You are responsible for securing access to your device, your operating system user account, your App Passwords, and any exported database backups or .cst stores, as well as choosing appropriate TLS/SSL settings for your mail servers.',
        ),
        LegalSection(
          heading: 'Service limitations',
          body:
              'Email synchronization, sending, and search depend on your device hardware, local storage, network connection, server configuration, and third-party provider availability.',
        ),
        LegalSection(
          heading: 'Warranty disclaimer',
          body:
              'To the fullest extent permitted by applicable law, Celestial Mail is provided "as is" and "as available" without warranties of any kind, whether express, implied, or statutory, including implied warranties of merchantability, fitness for a particular purpose, and non-infringement.',
        ),
        LegalSection(
          heading: 'Limitation of liability',
          body:
              'To the fullest extent permitted by applicable law, Celestial Code Co. shall not be liable for any indirect, incidental, special, consequential, or punitive damages, or any loss of data, emails, profits, or revenue arising out of or related to your use of or inability to use Celestial Mail.',
        ),
        LegalSection(
          heading: 'Changes to terms',
          body:
              'Celestial Code Co. may update these Terms & Conditions in future releases of Celestial Mail. Continued use of an updated release constitutes acceptance of the updated terms.',
        ),
        LegalSection(
          heading: 'Contact information',
          body:
              'For questions regarding these Terms & Conditions, please contact Celestial Code Co. through the official distribution channel or support contact published with your release.',
        ),
      ],
    );
  }
}
