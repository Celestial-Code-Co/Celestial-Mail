# Celestial Mail Privacy Policy

**Last updated: 5 December 2026**

This Privacy Policy explains how Celestial Mail ("the Application") handles information when you use our Windows desktop email client.

Celestial Mail is designed as a local-first email application. It connects to email and identity providers selected by you and stores application data on your device. Network communication is necessary for email synchronization, authentication, and sending messages.

## 1. Information We Handle

Depending on the accounts and features you use, the Application may handle:

- Email addresses and account configuration.
- Email messages, folders, metadata, and attachments.
- Contacts, calendar entries, and tasks.
- Application preferences and settings.
- Authentication information, including OAuth tokens and account credentials.
- Imported, exported, and backed-up email data.

## 2. Local Data Storage

Celestial Mail stores application data on your Windows device.

Local data may include:

- Email messages and message metadata.
- Contacts, calendar entries, and tasks.
- Downloaded attachments.
- Application settings and account configuration.
- Search indexes and local backups.

The application database is not encrypted by the Application. Protect your Windows account and device against unauthorized access.

Account passwords and OAuth token bundles are stored separately using Windows Credential Manager and Windows credential protection facilities (DPAPI), where supported by the implementation.

These protections do not mean that every local file, attachment, export, or database backup is encrypted.

## 3. Email Providers and Third Parties

When you connect an email account, Celestial Mail communicates with the provider you select.

This may involve:

- IMAP or POP connections to retrieve email.
- SMTP connections to send email.
- OAuth authentication with supported identity providers.
- Token refresh and account synchronization.

Your email provider independently processes your information under its own privacy policy and terms.

Celestial Mail does not control the privacy practices, security, or availability of third-party providers.

## 4. Attachments, Imports, Exports and Backups

Attachments, imported messages, exported messages, and backups may be stored locally on your device.

The native `.cma` archive format is not encrypted. A standalone SQLite database backup does not include attachment files.

You are responsible for keeping exported files and backups secure.

## 5. Remote Content and External Links

Email messages may contain external links, images, and other remotely hosted content.

Opening a link or loading remote content may cause your device to communicate with an external server. That server may receive technical information such as your IP address and request information.

Only open links and remote content from sources you trust.

## 6. Analytics and Diagnostics

This policy does not make a blanket guarantee that the Application or its third-party dependencies never perform telemetry, diagnostics, or other network requests.

For implementation-specific details, refer to the Application's published source code and the behavior of the version you install.

## 7. Data Retention and Deletion

Local information may remain on your device until you delete it through the Application or remove the relevant local files.

Uninstalling Celestial Mail may not automatically delete its separate data directory.

Deleting local data does not delete copies of messages stored by your email provider, recipients, or other third parties. You must manage those copies through the relevant services.

## 8. Children's Privacy

Celestial Mail is a general-purpose desktop email application and is not specifically designed for children.

If you have a privacy concern involving a child's information, contact the project maintainers through the repository's support channels.

## 9. Security

We take reasonable steps through the Application's design and implementation to protect locally stored account authentication information.

However, no software or storage system can be guaranteed completely secure. You are responsible for protecting your device, Windows account, and email accounts.

## 10. Changes to This Policy

This Privacy Policy may be updated as Celestial Mail develops.

The revision date at the top of this document indicates when this policy was last updated. Please review this page periodically.

## 11. Contact

For questions about this Privacy Policy or Celestial Mail, use the project's GitHub repository:

https://github.com/celestialcodeco/Celestial-Mail

Please do not publish passwords, authentication tokens, private email contents, or other sensitive information in public issues.

---

This document is informational and does not constitute legal advice.
