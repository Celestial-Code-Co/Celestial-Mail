import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/core/auth/server_autodiscovery.dart';

void main() {
  test('uses the Zoho preset for supported server configuration', () async {
    final settings = await ServerAutodiscovery.discover('user@zoho.com');

    expect(settings, isNotNull);
    final discovered = settings!;
    expect(discovered.incomingProtocol, 'imap');
    expect(discovered.incomingHost, 'imap.zoho.com');
    expect(discovered.incomingPort, 993);
    expect(discovered.incomingSsl, isTrue);
    expect(discovered.smtpHost, 'smtp.zoho.com');
    expect(discovered.smtpPort, 465);
    expect(discovered.smtpSsl, isTrue);
  });

  test(
    'uses Fastmail preset including its supported alternate domain',
    () async {
      final settings = await ServerAutodiscovery.discover('user@fastmail.fm');

      expect(settings, isNotNull);
      final discovered = settings!;
      expect(discovered.incomingHost, 'imap.fastmail.com');
      expect(discovered.smtpHost, 'smtp.fastmail.com');
      expect(discovered.source, 'Built-in Fastmail preset');
    },
  );

  test(
    'uses built-in Gmail preset for IMAP and POP3 without enabling OAuth',
    () async {
      final imapSettings = await ServerAutodiscovery.discover('user@gmail.com');
      expect(imapSettings, isNotNull);
      expect(imapSettings!.incomingProtocol, 'imap');
      expect(imapSettings.incomingHost, 'imap.gmail.com');
      expect(imapSettings.incomingPort, 993);
      expect(imapSettings.incomingSsl, isTrue);
      expect(imapSettings.smtpHost, 'smtp.gmail.com');
      expect(imapSettings.smtpPort, 465);
      expect(imapSettings.smtpSsl, isTrue);

      final popSettings = await ServerAutodiscovery.discover(
        'user@googlemail.com',
        preferredProtocol: 'pop3',
      );
      expect(popSettings, isNotNull);
      expect(popSettings!.incomingProtocol, 'pop3');
      expect(popSettings.incomingHost, 'pop.gmail.com');
      expect(popSettings.incomingPort, 995);
      expect(popSettings.incomingSsl, isTrue);
      expect(popSettings.smtpHost, 'smtp.gmail.com');
      expect(popSettings.smtpPort, 465);
      expect(popSettings.smtpSsl, isTrue);
    },
  );
}
