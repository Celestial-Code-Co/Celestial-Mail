import 'dart:convert';
import 'dart:io';

import 'package:celestial_mail/core/auth/oauth_service.dart';
import 'package:celestial_mail/core/contacts/contacts_sync_service.dart';
import 'package:celestial_mail/core/models/contact.dart';
import 'package:celestial_mail/core/models/email_account.dart';
import 'package:celestial_mail/core/rust/native_mail_service.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

class _FakeNativeMailService implements NativeMailService {
  final Map<String, String> settings = {};
  final Map<String, String> credentials = {};
  final Map<String, ContactRecord> contacts = {};

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);

  @override
  Future<Map<String, String>> getSettings() async => Map.of(settings);

  @override
  Future<void> setSetting(String key, String value) async {
    settings[key] = value;
  }

  @override
  Future<String> getAccountAccessCredential(String accountId) async =>
      credentials[accountId] ?? 'test-token';

  @override
  Future<ContactRecord> saveContact(ContactRecord contact) async {
    contacts[contact.id] = contact;
    return contact;
  }

  @override
  Future<void> deleteContact(String id) async {
    contacts.remove(id);
  }

  @override
  Future<List<ContactRecord>> getContacts() async => contacts.values.toList();
}

void main() {
  late Directory tempDir;
  late _FakeNativeMailService fakeNative;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('celestial_contacts_test_');
    fakeNative = _FakeNativeMailService();
  });

  tearDown(() async {
    if (await tempDir.exists()) {
      await tempDir.delete(recursive: true);
    }
  });

  test('Google contact sync is disabled and makes no requests', () async {
    const acc = EmailAccount(
      id: 'acc_google',
      displayName: 'Gmail',
      emailAddress: 'user@gmail.com',
      providerType: ProviderType.gmail,
      authMode: AuthMode.oauth2,
      hasCredentials: true,
    );
    var requestCount = 0;
    final mockClient = MockClient((_) async {
      requestCount++;
      return http.Response('Unexpected request', 500);
    });

    final service = ContactsSyncService(
      client: mockClient,
      native: fakeNative,
      storageRootOverride: tempDir.path,
    );

    expect(ContactsSyncService.supportsAccount(acc), isFalse);
    final report = await service.syncAccount(acc);
    const contact = ContactRecord(
      id: 'contact_google',
      accountId: 'acc_google',
      remoteId: 'people/contact',
      displayName: 'Ada Lovelace',
      email: 'ada@example.org',
      createdAt: 100,
    );
    expect(await service.pushLocalUpsert(acc, contact), isNull);
    await service.pushLocalDelete(acc, contact);

    expect(report.pulled, 0);
    expect(report.errors, isEmpty);
    expect(requestCount, 0);
  });

  test('Microsoft Graph delta syncs contacts, handles @removed, and fetches /photo/\$value', () async {
    const acc = EmailAccount(
      id: 'acc_ms',
      displayName: 'Outlook',
      emailAddress: 'user@outlook.com',
      providerType: ProviderType.outlook,
      authMode: AuthMode.oauth2,
      hasCredentials: true,
    );

    final mockClient = MockClient((request) async {
      if (request.url.path == '/v1.0/me/contacts/delta') {
        return http.Response(
          jsonEncode({
            'value': [
              {
                'id': 'ms-1',
                '@odata.etag': 'W/"etag-ms-1"',
                'displayName': 'Grace Hopper',
                'emailAddresses': [
                  {'address': 'grace@navy.mil'},
                ],
                'mobilePhone': '555-0142',
                'companyName': 'US Navy',
                'personalNotes': 'COBOL pioneer',
              },
              {
                'id': 'ms-gone',
                '@removed': {'reason': 'deleted'},
              },
            ],
            '@odata.deltaLink': 'https://graph.microsoft.com/v1.0/me/contacts/delta?\$deltatoken=xyz',
          }),
          200,
        );
      }
      if (request.url.path == '/v1.0/me/contacts/ms-1/photo/\$value') {
        return http.Response.bytes(
          [0xFF, 0xD8, 0xFF, 0xE0],
          200,
          headers: {'content-type': 'image/jpeg'},
        );
      }
      return http.Response('Not found', 404);
    });

    final service = ContactsSyncService(
      client: mockClient,
      native: fakeNative,
      storageRootOverride: tempDir.path,
    );
    final report = await service.syncAccount(acc);

    expect(report.errors, isEmpty);
    expect(report.pulled, 1);
    expect(report.deleted, 1);
    expect(report.photosSynced, 1);
    expect(
      fakeNative.settings['contacts_delta_link.acc_ms'],
      'https://graph.microsoft.com/v1.0/me/contacts/delta?\$deltatoken=xyz',
    );
    final grace = fakeNative.contacts['msgraph_acc_ms_ms-1']!;
    expect(grace.displayName, 'Grace Hopper');
    expect(grace.email, 'grace@navy.mil');
    expect(grace.photoPath, isNotNull);
    expect(File(grace.photoPath!).existsSync(), isTrue);
  });

  test('iCloud CardDAV discovers addressbook, parses vCard, and extracts inline PHOTO', () async {
    const acc = EmailAccount(
      id: 'acc_icloud',
      displayName: 'iCloud',
      emailAddress: 'user@icloud.com',
      providerType: ProviderType.icloud,
      authMode: AuthMode.appPassword,
      hasCredentials: true,
    );
    final photoBase64 = base64Encode([0x89, 0x50, 0x4E, 0x47]);

    final mockClient = MockClient((request) async {
      if (request.method == 'PROPFIND' && request.url.path == '/') {
        return http.Response(
          '<multistatus><response><propstat><prop><current-user-principal><href>/123/principal/</href></current-user-principal></prop></propstat></response></multistatus>',
          207,
        );
      }
      if (request.method == 'PROPFIND' &&
          request.url.path == '/123/principal/') {
        return http.Response(
          '<multistatus><response><propstat><prop><addressbook-home-set><href>/123/carddavhome/</href></addressbook-home-set></prop></propstat></response></multistatus>',
          207,
        );
      }
      if (request.method == 'PROPFIND' &&
          request.url.path == '/123/carddavhome/') {
        return http.Response(
          '<multistatus><response><href>/123/carddavhome/card/</href><propstat><prop><resourcetype><collection/><addressbook/></resourcetype></prop></propstat></response></multistatus>',
          207,
        );
      }
      if (request.method == 'REPORT' &&
          request.url.path == '/123/carddavhome/card/') {
        final vcard = [
          'BEGIN:VCARD',
          'VERSION:3.0',
          'UID:icloud-uid-9',
          'FN:Alan Turing',
          'EMAIL:alan@bletchley.uk',
          'TEL:+44-1908-640404',
          'ORG:GC&CS',
          'PHOTO;ENCODING=b;TYPE=PNG:$photoBase64',
          'END:VCARD',
        ].join('\r\n');
        return http.Response(
          '<multistatus><response><propstat><prop><address-data>$vcard</address-data></prop></propstat></response></multistatus>',
          207,
        );
      }
      return http.Response('Unexpected ${request.method} ${request.url}', 404);
    });

    final service = ContactsSyncService(
      client: mockClient,
      native: fakeNative,
      storageRootOverride: tempDir.path,
    );
    final report = await service.syncAccount(acc);

    expect(report.errors, isEmpty);
    expect(report.pulled, 1);
    expect(report.photosSynced, 1);
    expect(
      fakeNative.settings['contacts_icloud_url.acc_icloud'],
      'https://contacts.icloud.com/123/carddavhome/card/',
    );
    final alan = fakeNative.contacts['icloud_acc_icloud_icloud-uid-9']!;
    expect(alan.displayName, 'Alan Turing');
    expect(alan.email, 'alan@bletchley.uk');
    expect(alan.company, 'GC&CS');
    expect(alan.photoPath, isNotNull);
    expect(File(alan.photoPath!).existsSync(), isTrue);
  });

  test('Google OAuth is disabled while Microsoft contacts scopes remain', () {
    expect(OAuthService.descriptorFor(ProviderType.gmail), isNull);
    expect(OAuthService.scopesForProvider(ProviderType.gmail), isEmpty);

    final withContactsMs = OAuthService.scopesForProvider(
      ProviderType.outlook,
      capabilities: {
        ...OAuthService.defaultMailCapabilities,
        OAuthCapability.syncContacts,
      },
    );
    expect(
      withContactsMs.contains('https://graph.microsoft.com/Contacts.ReadWrite'),
      isTrue,
    );
  });
}
