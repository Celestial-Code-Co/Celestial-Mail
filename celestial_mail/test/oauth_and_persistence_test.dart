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

  test(
    'OAuthService performs Microsoft PKCE loopback flow without client secret',
    () async {
      final tokenServer = await HttpServer.bind(
        InternetAddress.loopbackIPv4,
        0,
      );
      addTearDown(() async => tokenServer.close(force: true));

      String? capturedTokenRequestBody;
      tokenServer.listen((HttpRequest req) async {
        capturedTokenRequestBody = await utf8.decoder.bind(req).join();
        req.response
          ..statusCode = HttpStatus.ok
          ..headers.contentType = ContentType.json
          ..write(
            jsonEncode({
              'access_token': 'test-access-token',
              'refresh_token': 'test-refresh-token',
              'expires_in': 3600,
              'token_type': 'Bearer',
            }),
          );
        await req.response.close();
      });

      Uri? openedBrowserUri;
      final descriptor = OAuthProviderDescriptor(
        providerType: ProviderType.outlook,
        displayName: 'Outlook.com',
        clientIdSettingKey: 'oauth.client_id.outlookcom',
        authorizeEndpoint:
            'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
        tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
        scope: 'offline_access openid email',
      );

      final result = await OAuthService.instance.authenticate(
        provider: ProviderType.outlook,
        clientId: 'ms-public-client-id',
        loginHint: 'user@example.org',
        overrideDescriptor: descriptor,
        browserLauncher: (uri) async {
          openedBrowserUri = uri;
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final state = uri.queryParameters['state']!;
          final callbackClient = HttpClient();
          try {
            final cbReq = await callbackClient.getUrl(
              redirectUri.replace(
                queryParameters: {'code': 'auth-code-xyz', 'state': state},
              ),
            );
            final cbResp = await cbReq.close();
            await cbResp.drain<void>();
          } finally {
            callbackClient.close();
          }
        },
      );

      expect(openedBrowserUri, isNotNull);
      expect(openedBrowserUri!.host, 'login.microsoftonline.com');
      expect(
        openedBrowserUri!.queryParameters['code_challenge_method'],
        'S256',
      );
      expect(
        openedBrowserUri!.queryParameters['client_id'],
        'ms-public-client-id',
      );

      expect(capturedTokenRequestBody, isNotNull);
      expect(
        capturedTokenRequestBody!,
        contains('grant_type=authorization_code'),
      );
      expect(capturedTokenRequestBody!, contains('code=auth-code-xyz'));
      expect(capturedTokenRequestBody!, contains('code_verifier='));
      expect(capturedTokenRequestBody!, isNot(contains('client_secret')));

      expect(result.accessToken, 'test-access-token');
      expect(result.refreshToken, 'test-refresh-token');
      final credsMap =
          jsonDecode(result.toCredentialJson()) as Map<String, dynamic>;
      expect(credsMap['access_token'], 'test-access-token');
      expect(credsMap['refresh_token'], 'test-refresh-token');
      expect(credsMap['client_id'], 'ms-public-client-id');
    },
  );

  test(
    'OAuthService uses public Microsoft PKCE without client secrets',
    () async {
      expect(OAuthService.descriptorFor(ProviderType.gmail), isNull);
      final tokenServer = await HttpServer.bind(
        InternetAddress.loopbackIPv4,
        0,
      );
      addTearDown(() async => tokenServer.close(force: true));

      String? lastTokenBody;
      tokenServer.listen((HttpRequest req) async {
        lastTokenBody = await utf8.decoder.bind(req).join();
        req.response
          ..statusCode = HttpStatus.ok
          ..headers.contentType = ContentType.json
          ..write(
            jsonEncode({
              'access_token': 'tok-123',
              'refresh_token': 'ref-456',
              'expires_in': 3600,
            }),
          );
        await req.response.close();
      });

      Future<void> simulateCallback(Uri uri) async {
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        final state = uri.queryParameters['state']!;
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(
            redirectUri.replace(
              queryParameters: {'code': 'code-999', 'state': state},
            ),
          );
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          client.close();
        }
      }

      final msDescriptor = OAuthProviderDescriptor(
        providerType: ProviderType.outlook,
        displayName: 'Outlook.com',
        clientIdSettingKey: 'oauth.client_id.outlookcom',
        supportsOptionalClientSecret: false,
        authorizeEndpoint:
            'https://login.microsoftonline.com/consumers/oauth2/v2/authorize',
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
      final msJson =
          jsonDecode(msResult.toCredentialJson()) as Map<String, dynamic>;
      expect(msJson.containsKey('client_secret'), isFalse);
    },
  );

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
          ..write(
            jsonEncode({
              'error': 'invalid_request',
              'error_description': 'client_secret is missing.',
            }),
          );
      } else {
        req.response
          ..statusCode = HttpStatus.ok
          ..headers.contentType = ContentType.json
          ..write(
            jsonEncode({
              'access_token': 'test-closed-listener-access-token',
              'refresh_token': 'test-closed-listener-refresh-token',
              'expires_in': 3600,
            }),
          );
      }
      await req.response.close();
    });

    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.outlook,
      displayName: 'Outlook.com',
      clientIdSettingKey: 'oauth.client_id.outlookcom',
      authorizeEndpoint:
          'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:${tokenServer.port}/token',
      scope: 'offline_access openid email',
    );

    int? callbackPort;
    await OAuthService.instance.authenticate(
      provider: ProviderType.outlook,
      clientId: 'ms-public-client-id',
      overrideDescriptor: descriptor,
      browserLauncher: (uri) async {
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        callbackPort = redirectUri.port;
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(
            redirectUri.replace(
              queryParameters: {
                'code': 'auth-code-close-test',
                'state': uri.queryParameters['state']!,
              },
            ),
          );
          final cbResp = await cbReq.close();
          await cbResp.drain<void>();
        } finally {
          client.close();
        }
      },
    );

    expect(callbackPort, isNotNull);
    await expectLater(
      Socket.connect(
        InternetAddress.loopbackIPv4,
        callbackPort!,
        timeout: const Duration(milliseconds: 500),
      ),
      throwsA(isA<SocketException>()),
    );

    rejectWithMissingSecret = true;
    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.outlook,
        clientId: 'misconfigured-web-client-id',
        overrideDescriptor: descriptor,
        browserLauncher: (uri) async {
          final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
          final client = HttpClient();
          try {
            final cbReq = await client.getUrl(
              redirectUri.replace(
                queryParameters: {
                  'code': 'auth-code-secret-err',
                  'state': uri.queryParameters['state']!,
                },
              ),
            );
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

  test(
    'OAuthService rejects disabled provider overrides before browser launch',
    () async {
      final googleDescriptor = OAuthProviderDescriptor(
        providerType: ProviderType.gmail,
        displayName: 'Disabled provider',
        clientIdSettingKey: 'disabled.client_id',
        authorizeEndpoint: 'https://example.invalid/authorize',
        tokenEndpoint: 'https://example.invalid/token',
        scope: 'openid email',
      );

      var launchedBrowser = false;
      await expectLater(
        OAuthService.instance.authenticate(
          provider: ProviderType.gmail,
          clientId: 'disabled-provider-id',
          overrideDescriptor: googleDescriptor,
          browserLauncher: (_) async {
            launchedBrowser = true;
          },
        ),
        throwsA(
          isA<Exception>().having(
            (e) => e.toString(),
            'message',
            contains('temporarily disabled'),
          ),
        ),
      );
      expect(launchedBrowser, isFalse);
    },
  );

  test(
    'PKCE verifier and OAuth state generation produce unique, valid values',
    () {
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
    },
  );

  test(
    'OAuthService rejects invalid state and prevents callback replay',
    () async {
      int? replayStatusCode;
      final descriptor = OAuthProviderDescriptor(
        providerType: ProviderType.microsoft365,
        displayName: 'Microsoft 365',
        clientIdSettingKey: 'oauth.client_id.microsoft365',
        authorizeEndpoint:
            'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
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
              final badReq = await client.getUrl(
                redirectUri.replace(
                  queryParameters: {
                    'code': 'auth-code',
                    'state': 'wrong-state',
                  },
                ),
              );
              final badResp = await badReq.close();
              expect(badResp.statusCode, HttpStatus.badRequest);
              await badResp.drain<void>();

              final replayReq = await client.getUrl(
                redirectUri.replace(
                  queryParameters: {
                    'code': 'auth-code',
                    'state': uri.queryParameters['state']!,
                  },
                ),
              );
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
    },
  );

  test('OAuthService times out when no callback arrives', () async {
    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.outlook,
      displayName: 'Outlook.com',
      clientIdSettingKey: 'oauth.client_id.outlookcom',
      authorizeEndpoint:
          'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
      tokenEndpoint: 'http://127.0.0.1:9/unused',
      scope: 'openid email',
    );

    await expectLater(
      OAuthService.instance.authenticate(
        provider: ProviderType.outlook,
        clientId: 'ms-client-id',
        overrideDescriptor: descriptor,
        timeout: const Duration(milliseconds: 100),
        browserLauncher: (_) async {},
      ),
      throwsA(isA<TimeoutException>()),
    );
  });

  test(
    'OAuthService supports user cancellation via OAuthCancellationToken',
    () async {
      final token = OAuthCancellationToken();
      final descriptor = OAuthProviderDescriptor(
        providerType: ProviderType.outlook,
        displayName: 'Outlook.com',
        clientIdSettingKey: 'oauth.client_id.outlookcom',
        authorizeEndpoint:
            'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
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
            Future<void>.delayed(
              const Duration(milliseconds: 40),
              token.cancel,
            );
          },
        ),
        throwsA(isA<OAuthCancelledException>()),
      );
    },
  );

  test(
    'OAuthService handles token exchange JSON and non-JSON errors',
    () async {
      final tokenServer = await HttpServer.bind(
        InternetAddress.loopbackIPv4,
        0,
      );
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
            ..write(
              jsonEncode({
                'error': 'invalid_grant',
                'error_description': 'Code verifier mismatch',
              }),
            );
        }
        await req.response.close();
      });

      Future<void> sendCodeCallback(Uri uri) async {
        final redirectUri = Uri.parse(uri.queryParameters['redirect_uri']!);
        final state = uri.queryParameters['state']!;
        final client = HttpClient();
        try {
          final cbReq = await client.getUrl(
            redirectUri.replace(
              queryParameters: {'code': 'auth-code', 'state': state},
            ),
          );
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
        authorizeEndpoint:
            'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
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
    },
  );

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
        ..write(
          jsonEncode({
            'access_token': 'ms-access-token',
            'refresh_token': 'ms-refresh-token',
            'id_token': fakeIdToken,
            'expires_in': 3600,
          }),
        );
      await req.response.close();
    });

    final descriptor = OAuthProviderDescriptor(
      providerType: ProviderType.microsoft365,
      displayName: 'Microsoft 365',
      clientIdSettingKey: 'oauth.client_id.microsoft365',
      authorizeEndpoint:
          'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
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
          final cbReq = await client.getUrl(
            redirectUri.replace(
              queryParameters: {
                'code': 'ms-code',
                'state': uri.queryParameters['state']!,
              },
            ),
          );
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
            final cbReq = await client.getUrl(
              redirectUri.replace(
                queryParameters: {
                  'error': 'access_denied',
                  'error_description': 'AADSTS50020: User account from identity provider does not exist in tenant',
                  'state': uri.queryParameters['state']!,
                },
              ),
            );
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

  test(
    'OAuthService disables Google scopes and preserves Microsoft scopes',
    () {
      expect(OAuthService.descriptorFor(ProviderType.gmail), isNull);
      expect(OAuthService.scopesForProvider(ProviderType.gmail), isEmpty);
      final msScopes = OAuthService.scopesForProvider(
        ProviderType.microsoft365,
      );
      expect(msScopes, isNot(contains('Calendars')));
      expect(msScopes, contains('offline_access'));
    },
  );

  test('Microsoft OAuth descriptors remain configured independently', () {
    final outlookDesc = OAuthService.descriptorFor(ProviderType.outlook)!;
    final m365Desc = OAuthService.descriptorFor(ProviderType.microsoft365)!;
    expect(outlookDesc.providerType, ProviderType.outlook);
    expect(m365Desc.providerType, ProviderType.microsoft365);
    expect(outlookDesc.tokenEndpoint, contains('login.microsoftonline.com'));
    expect(m365Desc.tokenEndpoint, contains('login.microsoftonline.com'));
  });
}
