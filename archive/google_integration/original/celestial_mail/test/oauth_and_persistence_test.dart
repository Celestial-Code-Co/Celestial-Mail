import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'package:flutter_test/flutter_test.dart';
import 'package:celestial_mail/core/auth/oauth_service.dart';
import 'package:celestial_mail/core/models/email_account.dart';

void main() {
  test('RFC 7636 Appendix B PKCE S256 challenge test vector matches', () {
    const verifier = 'dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk';
    const expectedChallenge = 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM';
    expect(OAuthService.computeS256Challenge(verifier), expectedChallenge);
  });

  test('OAuthService performs full PKCE loopback flow without client secret', () async {
    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    String? capturedTokenRequestBody;
    tokenServer.listen((HttpRequest req) async {
      capturedTokenRequestBody = await utf8.decoder.bind(req).join();
      req.response
        ..statusCode = HttpStatus.ok
        ..headers.contentType = ContentType.json
        ..write(jsonEncode({
          'access_token': 'fixture-access-token',
          'refresh_token': 'fixture-refresh-token',
          'expires_in': 3600,
          'token_type': 'Bearer',
        }));
      await req.response.close();
    });

    Uri? openedBrowserUri;
    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.gmail,
      displayName: 'Google',
      clientIdSettingKey: 'oauth.client_id.gmail',
      authorizeEndpoint: 'https://accounts.google.com/o/oauth2/v2/auth',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'openid email https://mail.google.com/',
      extraAuthParams: const {'access_type': 'offline', 'prompt': 'consent'},
      supportsOptionalClientSecret: true,
      clientSecretVaultKey: 'oauth_client_secret.gmail',
    );

    final result = await OAuthService.instance.authenticate(
      provider: ProviderType.gmail,
      clientId: '1234567890-desktop.apps.googleusercontent.com',
      loginHint: 'user@gmail.com',
      overrideDescriptor: descriptor,
      browserLauncher: (uri) async {
        openedBrowserUri = uri;
        // Simulate Google redirecting user back to loopback redirect_uri
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        final state = uri.queryParameters['state']!;
        final callbackClient = HttpClient();
        try {
          final cbReq = await callbackClient.getUrl(redirectUri.replace(queryParameters: {
            'code': 'auth-code-xyz',
            'state': state,
          }));
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          callbackClient.close();
        }
      },
    );

    expect(openedBrowserUri, isNotNull);
    expect(openedBrowserUri!.host, 'accounts.google.com');
    expect(openedBrowserUri!.queryParameters['code_challenge_method'], 'S256');
    expect(openedBrowserUri!.queryParameters['client_id'], '1234567890-desktop.apps.googleusercontent.com');
    expect(openedBrowserUri!.queryParameters['access_type'], 'offline');

    expect(capturedTokenRequestBody, isNotNull);
    expect(capturedTokenRequestBody!, contains('grant_type=authorization_code'));
    expect(capturedTokenRequestBody!, contains('code=auth-code-xyz'));
    expect(capturedTokenRequestBody!, contains('code_verifier='));
    expect(capturedTokenRequestBody!, isNot(contains('client_secret')));

    expect(result.accessToken, 'fixture-access-token');
    expect(result.refreshToken, 'fixture-refresh-token');
    final credsMap = jsonDecode(result.toCredentialJson()) as Map<String, dynamic>;
    expect(credsMap['access_token'], 'fixture-access-token');
    expect(credsMap['refresh_token'], 'fixture-refresh-token');
    expect(credsMap['client_id'], '1234567890-desktop.apps.googleusercontent.com');
  });

  test('OAuthService uses public Google and Microsoft PKCE without client secrets', () async {
    final realGoogleDesc = OAuthService.descriptorFor(ProviderType.gmail)!;
    expect(realGoogleDesc.supportsOptionalClientSecret, isFalse);
    expect(realGoogleDesc.clientSecretVaultKey, isNull);
    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    String? lastTokenBody;
    tokenServer.listen((HttpRequest req) async {
      lastTokenBody = await utf8.decoder.bind(req).join();
      req.response
        ..statusCode = HttpStatus.ok
        ..headers.contentType = ContentType.json
        ..write(jsonEncode({
          'access_token': 'tok-123',
          'refresh_token': 'ref-456',
          'expires_in': 3600,
        }));
      await req.response.close();
    });

    Future<void> simulateCallback(Uri uri) async {
      final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
      final state = uri.queryParameters['state']!;
      final client = HttpClient();
      try {
        final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
          'code': 'code-999',
          'state': state,
        }));
        final cbResp = await cbReq.close();
        await cbResp.drain<void>();
      } finally {
        client.close();
      }
    }

    final googleDescriptor = OAuthProviderDescriptor(
      providerType: ProviderType.gmail,
      displayName: realGoogleDesc.displayName,
      clientIdSettingKey: realGoogleDesc.clientIdSettingKey,
      supportsOptionalClientSecret: realGoogleDesc.supportsOptionalClientSecret,
      clientSecretVaultKey: realGoogleDesc.clientSecretVaultKey,
      authorizeEndpoint: realGoogleDesc.authorizeEndpoint,
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: realGoogleDesc.scope,
      extraAuthParams: realGoogleDesc.extraAuthParams,
    );

    final googleResult = await OAuthService.instance.authenticate(
      provider: ProviderType.gmail,
      clientId: 'google-desktop-id',
      overrideDescriptor: googleDescriptor,
      browserLauncher: simulateCallback,
    );

    expect(lastTokenBody, isNot(contains('client_secret')));
    final googleJson = jsonDecode(googleResult.toCredentialJson()) as Map<String, dynamic>;
    expect(googleJson.containsKey('client_secret'), isFalse);

    final msDescriptor = OAuthProviderDescriptor(
      providerType: ProviderType.outlook,
      displayName: 'Outlook.com',
      clientIdSettingKey: 'oauth.client_id.outlookcom',
      supportsOptionalClientSecret: false,
      authorizeEndpoint: 'https://login.microsoftonline.com/consumers/oauth2/v2/authorize',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'offline_access openid email',
    );

    final msResult = await OAuthService.instance.authenticate(
      provider: ProviderType.outlook,
      clientId: 'ms-public-client-guid',
      clientSecret: 'should-never-be-sent',
      overrideDescriptor: msDescriptor,
      browserLauncher: simulateCallback,
    );

    expect(lastTokenBody, isNot(contains('client_secret')));
    final msJson = jsonDecode(msResult.toCredentialJson()) as Map<String, dynamic>;
    expect(msJson.containsKey('client_secret'), isFalse);
  });

  test('OAuthService preserves the token endpoint error without claiming every Desktop client needs a secret', () async {
    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    var rejectWithMissingSecret = false;
    tokenServer.listen((HttpRequest req) async {
      await req.drain<void>();
      if (rejectWithMissingSecret) {
        req.response
          ..statusCode = HttpStatus.badRequest
          ..headers.contentType = ContentType.json
          ..write(jsonEncode({
            'error': 'invalid_request',
            'error_description': 'client_secret is missing.',
          }));
      } else {
        req.response
          ..statusCode = HttpStatus.ok
          ..headers.contentType = ContentType.json
          ..write(jsonEncode({
            'access_token': 'fixture-closed-listener-access-token',
            'refresh_token': 'fixture-closed-listener-refresh-token',
            'expires_in': 3600,
          }));
      }
      await req.response.close();
    });

    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.gmail,
      displayName: 'Google',
      clientIdSettingKey: 'oauth.client_id.gmail',
      authorizeEndpoint: 'https://accounts.google.com/o/oauth2/v2/auth',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'openid email https://mail.google.com/',
    );

    int? callbackPort;
    await OAuthService.instance.authenticate(
      provider: ProviderType.gmail,
      clientId: 'google-public-client-id',
      overrideDescriptor: descriptor,
      browserLauncher: (uri) async {
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        callbackPort = redirectUri.port;
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
            'code': 'auth-code-close-test',
            'state': uri.queryParameters['state']!,
          }));
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          client.close();
        }
      },
    );

    expect(callbackPort, isNotNull);
    await expectLater(
      Socket.connect(InternetAddress.loopbackIPv4, callbackPort!, timeout: const Duration(milliseconds: 500)),
      throwsA(isA<SocketException>()),
    );

    rejectWithMissingSecret = true;
    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.gmail,
        clientId: 'misconfigured-web-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: (uri) async {
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final client = HttpClient();
          try {
            final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
              'code': 'auth-code-secret-err',
              'state': uri.queryParameters['state']!,
            }));
            final cbResp = await cbReq.close();
            await cbResp.drain<void>();
          } finally {
            client.close();
          }
        },
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          allOf(
            contains('HTTP 400'),
            contains('invalid_request'),
            contains('client_secret is missing.'),
            isNot(contains('auth-code-secret-err')),
            isNot(contains('Desktop OAuth clients require client_secret')),
          ),
        ),
      ),
    );
  });

  test('OAuthService explains 403 access_denied Testing mode clearly for Gmail', () async {
    final googleDescriptor = OAuthProviderDescriptor(
      providerType: ProviderType.gmail,
      displayName: 'Google',
      clientIdSettingKey: 'oauth.client_id.gmail',
      supportsOptionalClientSecret: true,
      authorizeEndpoint: 'https://accounts.google.com/o/oauth2/v2/auth',
      tokenEndpoint: 'http://127.0.0.1:9/unused',
      scope: 'openid email https://mail.google.com/',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.gmail,
        clientId: 'google-desktop-id',
        overrideDescriptor: googleDescriptor,
        browserLauncher: (uri) async {
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final state = uri.queryParameters['state']!;
          final client = HttpClient();
          try {
            final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
              'error': 'access_denied',
              'state': state,
            }));
            final cbResp = await cbReq.close();
            await cbResp.drain<void>();
          } finally {
            client.close();
          }
        },
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          allOf(contains('access_denied'), contains('Test users'), contains('App Password')),
        ),
      ),
    );
  });

  test('PKCE verifier and OAuth state generation produce unique, valid values', () {
    final v1 = OAuthService.generateCodeVerifier();
    final v2 = OAuthService.generateCodeVerifier();
    expect(v1.length, 64);
    expect(v2.length, 64);
    expect(v1, isNot(v2));
    expect(RegExp(r'^[A-Za-z0-9\-._~]{43,128}$').hasMatch(v1), isTrue);

    final s1 = OAuthService.generateState();
    final s2 = OAuthService.generateState();
    expect(s1.length, greaterThanOrEqualTo(24));
    expect(s1, isNot(s2));
  });

  test('OAuthService rejects invalid state and prevents callback replay', () async {
    int? replayStatusCode;
    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.microsoft365,
      displayName: 'Microsoft 365',
      clientIdSettingKey: 'oauth.client_id.microsoft365',
      authorizeEndpoint: 'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:9/unused',
      scope: 'offline_access openid email',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.microsoft365,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: (uri) async {
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final client = HttpClient();
          try {
            final badReq = await client.getUrl(redirectUri.replace(queryParameters: {
              'code': 'auth-code',
              'state': 'wrong-state',
            }));
            final badResp = await badReq.close();
            expect(badResp.statusCode, HttpStatus.badRequest);
            await badResp.drain<void>();

            final replayReq = await client.getUrl(redirectUri.replace(queryParameters: {
              'code': 'auth-code',
              'state': uri.queryParameters['state']!,
            }));
            final replayResp = await replayReq.close();
            replayStatusCode = replayResp.statusCode;
            await replayResp.drain<void>();
          } finally {
            client.close();
          }
        },
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          contains('Invalid OAuth callback state'),
        ),
      ),
    );
    expect(replayStatusCode, HttpStatus.conflict);
  });

  test('OAuthService times out when no callback arrives', () async {
    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.gmail,
      displayName: 'Google',
      clientIdSettingKey: 'oauth.client_id.gmail',
      authorizeEndpoint: 'https://accounts.google.com/o/oauth2/v2/auth',
      tokenEndpoint: 'http://127.0.0.1:9/unused',
      scope: 'openid email',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.gmail,
        clientId: 'google-client-id',
        overrideDescriptor: descriptor,
        timeout: const Duration(milliseconds: 100),
        browserLauncher: (_) async {},
      ),
      throwsA(isA<TimeoutException>()),
    );
  });

  test('OAuthService supports user cancellation via OAuthCancellationToken', () async {
    final token = OAuthCancellationToken();
    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.outlook,
      displayName: 'Outlook.com',
      clientIdSettingKey: 'oauth.client_id.outlookcom',
      authorizeEndpoint: 'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:9/unused',
      scope: 'offline_access openid email',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.outlook,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        cancellationToken: token,
        browserLauncher: (_) async {
          Future<void>.delayed(const Duration(milliseconds: 40), token.cancel);
        },
      ),
      throwsA(isA<OAuthCancelledException>()),
    );
  });

  test('OAuthService handles token exchange JSON and non-JSON errors', () async {
    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    var returnNonJson = false;
    tokenServer.listen((HttpRequest req) async {
      await req.drain<void>();
      if (returnNonJson) {
        req.response
          ..statusCode = HttpStatus.badGateway
          ..headers.contentType = ContentType.html
          ..write('<html><body>Bad Gateway</body></html>');
      } else {
        req.response
          ..statusCode = HttpStatus.badRequest
          ..headers.contentType = ContentType.json
          ..write(jsonEncode({
            'error': 'invalid_grant',
            'error_description': 'Code verifier mismatch',
          }));
      }
      await req.response.close();
    });

    Future<void> sendCodeCallback(Uri uri) async {
      final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
      final state = uri.queryParameters['state']!;
      final client = HttpClient();
      try {
        final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
          'code': 'auth-code',
          'state': state,
        }));
        final cbResp = await cbReq.close();
        await cbResp.drain<void>();
      } finally {
        client.close();
      }
    }

    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.microsoft365,
      displayName: 'Microsoft 365',
      clientIdSettingKey: 'oauth.client_id.microsoft365',
      authorizeEndpoint: 'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'offline_access openid email',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.microsoft365,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: sendCodeCallback,
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          contains('Code verifier mismatch'),
        ),
      ),
    );

    returnNonJson = true;
    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.microsoft365,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: sendCodeCallback,
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          contains('non-JSON response'),
        ),
      ),
    );
  });

  test('OAuthService formats Microsoft tenant/consent errors and extracts id_token claims', () async {
    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    String base64UrlNoPad(Map<String, dynamic> map) =>
        base64Url.encode(utf8.encode(jsonEncode(map))).replaceAll('=', '');

    final fakeIdToken =
        '${base64UrlNoPad({'alg': 'RS256'})}.${base64UrlNoPad({'preferred_username': 'alex@contoso.com', 'name': 'Alex Rivera'})}.sig';

    tokenServer.listen((HttpRequest req) async {
      await req.drain<void>();
      req.response
        ..statusCode = HttpStatus.ok
        ..headers.contentType = ContentType.json
        ..write(jsonEncode({
          'access_token': 'ms-access-token',
          'refresh_token': 'ms-refresh-token',
          'id_token': fakeIdToken,
          'expires_in': 3600,
        }));
      await req.response.close();
    });

    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.microsoft365,
      displayName: 'Microsoft 365',
      clientIdSettingKey: 'oauth.client_id.microsoft365',
      authorizeEndpoint: 'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'offline_access openid email profile',
    );

    final result = await OAuthService.instance.authenticate(
      provider: ProviderType.microsoft365,
      clientId: 'ms-client-id',
      overrideDescriptor: descriptor,
      browserLauncher: (uri) async {
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
            'code': 'ms-code',
            'state': uri.queryParameters['state']!,
          }));
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          client.close();
        }
      },
    );

    expect(result.email, 'alex@contoso.com');
    expect(result.displayName, 'Alex Rivera');

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.microsoft365,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: (uri) async {
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final client = HttpClient();
          try {
            final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
              'error': 'access_denied',
              'error_description': 'AADSTS50020: User account from identity provider does not exist in tenant',
              'state': uri.queryParameters['state']!,
            }));
            final cbResp = await cbReq.close();
            await cbResp.drain<void>();
          } finally {
            client.close();
          }
        },
      ),
      throwsA(
        isA<Exception>().having(
          (e) => e.toString(),
          'message',
          contains('AADSTS50020'),
        ),
      ),
    );
  });

  test('OAuthService scopesForProvider omits Calendar and separates permissions', () {
    final googleImapScopes = OAuthService.scopesForProvider(ProviderType.gmail);
    expect(googleImapScopes, isNot(contains('calendar')));
    expect(googleImapScopes, contains('openid email profile'));

    final googleRestReadOnly = OAuthService.scopesForProvider(
      ProviderType.gmail,
      capabilities: {OAuthCapability.readProfile, OAuthCapability.readMessages},
      useImapSmtpProtocol: false,
    );
    expect(googleRestReadOnly, contains('gmail.readonly'));
    expect(googleRestReadOnly, isNot(contains('gmail.send')));

    final msScopes = OAuthService.scopesForProvider(ProviderType.microsoft365);
    expect(msScopes, isNot(contains('Calendars')));
    expect(msScopes, contains('offline_access'));
  });

  test('Centralized Google Desktop Client ID config uses public PKCE flow and keeps Microsoft separate', () async {
    final googleDesc = OAuthService.descriptorFor(ProviderType.gmail)!;
    final outlookDesc = OAuthService.descriptorFor(ProviderType.outlook)!;
    final m365Desc = OAuthService.descriptorFor(ProviderType.microsoft365)!;

    expect(googleDesc.defaultClientId, isNotEmpty);
    expect(
      googleDesc.defaultClientId,
      '15520661871-qd28h9ed6lut363edad0nfiv3rt05m86.apps.googleusercontent.com',
    );
    expect(googleDesc.defaultClientId, endsWith('.apps.googleusercontent.com'));
    expect(googleDesc.supportsOptionalClientSecret, isFalse);
    expect(googleDesc.defaultClientSecret, isEmpty);
    expect(googleDesc.clientSecretVaultKey, isNull);
    expect(googleDesc.authorizeEndpoint, 'https://accounts.google.com/o/oauth2/v2/auth');
    expect(googleDesc.tokenEndpoint, 'https://oauth2.googleapis.com/token');

    // Microsoft OAuth configuration remains separate
    expect(outlookDesc.defaultClientId, isNot(googleDesc.defaultClientId));
    expect(m365Desc.defaultClientId, isNot(googleDesc.defaultClientId));
    expect(outlookDesc.tokenEndpoint, contains('login.microsoftonline.com'));
    expect(m365Desc.tokenEndpoint, contains('login.microsoftonline.com'));

    final tokenServer = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => tokenServer.close(force: true));

    String? capturedTokenBody;
    tokenServer.listen((HttpRequest req) async {
      capturedTokenBody = await utf8.decoder.bind(req).join();
      req.response
        ..statusCode = HttpStatus.ok
        ..headers.contentType = ContentType.json
        ..write(jsonEncode({
          'access_token': 'fixture-central-client-id-access-token',
          'refresh_token': 'fixture-central-client-id-refresh-token',
          'expires_in': 3600,
        }));
      await req.response.close();
    });

    final testDescriptor = OAuthProviderDescriptor(
      providerType: googleDesc.providerType,
      displayName: googleDesc.displayName,
      clientIdSettingKey: googleDesc.clientIdSettingKey,
      authorizeEndpoint: googleDesc.authorizeEndpoint,
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: googleDesc.scope,
      extraAuthParams: googleDesc.extraAuthParams,
      defaultClientId: googleDesc.defaultClientId,
    );

    Uri? capturedAuthUri;
    final result = await OAuthService.instance.authenticate(
      provider: ProviderType.gmail,
      clientId: googleDesc.defaultClientId,
      clientSecret: 'test-optional-secret',
      overrideDescriptor: testDescriptor,
      browserLauncher: (uri) async {
        capturedAuthUri = uri;
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(redirectUri.replace(queryParameters: {
            'code': 'central-auth-code',
            'state': uri.queryParameters['state']!,
          }));
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          client.close();
        }
      },
    );

    expect(capturedAuthUri?.queryParameters['client_id'], googleDesc.defaultClientId);
    expect(capturedAuthUri?.queryParameters['code_challenge_method'], 'S256');
    final authRedirectUri = capturedAuthUri!.queryParameters['redirect_uri']!;
    expect(capturedTokenBody, contains('client_id=${Uri.encodeQueryComponent(googleDesc.defaultClientId)}'));
    expect(capturedTokenBody, contains('redirect_uri=${Uri.encodeQueryComponent(authRedirectUri)}'));
    expect(capturedTokenBody, contains('grant_type=authorization_code'));
    expect(capturedTokenBody, contains('code_verifier='));
    expect(capturedTokenBody, isNot(contains('client_secret=')));
    expect(result.clientId, googleDesc.defaultClientId);
    expect(result.refreshToken, 'fixture-central-client-id-refresh-token');
    final credsMap = jsonDecode(result.toCredentialJson()) as Map<String, dynamic>;
    expect(credsMap['client_id'], googleDesc.defaultClientId);
    expect(credsMap['client_secret'], isNull);
  });
}
