import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';
import 'dart:math';
import 'package:ffi/ffi.dart';
import 'package:url_launcher/url_launcher.dart';
import '../models/email_account.dart';

typedef _ShellExecuteWC = IntPtr Function(
  Pointer<Void> hwnd,
  Pointer<Utf16> lpOperation,
  Pointer<Utf16> lpFile,
  Pointer<Utf16> lpParameters,
  Pointer<Utf16> lpDirectory,
  Int32 nShowCmd,
);
typedef _ShellExecuteWDart = int Function(
  Pointer<Void> hwnd,
  Pointer<Utf16> lpOperation,
  Pointer<Utf16> lpFile,
  Pointer<Utf16> lpParameters,
  Pointer<Utf16> lpDirectory,
  int nShowCmd,
);

class OAuthCancelledException implements Exception {
  final String message;
  const OAuthCancelledException([this.message = 'OAuth sign-in was cancelled.']);

  @override
  String toString() => message;
}

class OAuthCancellationToken {
  final Completer<void> _completer = Completer<void>();

  bool get isCancelled => _completer.isCompleted;
  Future<void> get onCancel => _completer.future;

  void cancel() {
    if (!_completer.isCompleted) {
      _completer.complete();
    }
  }
}

enum OAuthCapability {
  readProfile,
  readMessages,
  modifyMailbox,
  sendMessages,
  syncContacts,
}

class OAuthProviderDescriptor {
  final ProviderType providerType;
  final String displayName;
  final String clientIdSettingKey;
  final String? clientSecretVaultKey;
  final bool supportsOptionalClientSecret;
  final String authorizeEndpoint;
  final String tokenEndpoint;
  final String? userInfoEndpoint;
  final String scope;
  final Map<String, String> extraAuthParams;
  final String defaultClientId;
  final String defaultClientSecret;

  const OAuthProviderDescriptor({
    required this.providerType,
    required this.displayName,
    required this.clientIdSettingKey,
    this.clientSecretVaultKey,
    this.supportsOptionalClientSecret = false,
    required this.authorizeEndpoint,
    required this.tokenEndpoint,
    this.userInfoEndpoint,
    required this.scope,
    this.extraAuthParams = const {},
    this.defaultClientId = '',
    this.defaultClientSecret = '',
  });
}

class OAuthSignInResult {
  final String accessToken;
  final String? refreshToken;
  final int expiresAtSeconds;
  final String tokenEndpoint;
  final String clientId;
  final String? clientSecret;
  final String? email;
  final String? displayName;

  const OAuthSignInResult({
    required this.accessToken,
    required this.refreshToken,
    required this.expiresAtSeconds,
    required this.tokenEndpoint,
    required this.clientId,
    this.clientSecret,
    this.email,
    this.displayName,
  });

  String toCredentialJson() {
    return jsonEncode({
      'access_token': accessToken,
      if (refreshToken != null && refreshToken!.isNotEmpty) 'refresh_token': refreshToken,
      'token_endpoint': tokenEndpoint,
      'client_id': clientId,
      if (clientSecret != null && clientSecret!.trim().isNotEmpty)
        'client_secret': clientSecret!.trim(),
      'expires_at': expiresAtSeconds,
    });
  }
}

/// Implements OAuth 2.0 Authorization Code + PKCE (RFC 7636) using a local
/// loopback HTTP listener and the user's system browser. No credentials or
/// client secrets are hardcoded in the application.
class OAuthService {
  static final OAuthService instance = OAuthService._();
  OAuthService._();

  static const Set<OAuthCapability> defaultMailCapabilities = {
    OAuthCapability.readProfile,
    OAuthCapability.readMessages,
    OAuthCapability.modifyMailbox,
    OAuthCapability.sendMessages,
  };

  /// Returns the minimum scopes required for the requested capabilities.
  /// Separates profile identity, read, modify, and send permissions and omits
  /// unrelated scopes (such as Calendar) during initial mail account connection.
  static String scopesForProvider(
    ProviderType provider, {
    Set<OAuthCapability> capabilities = defaultMailCapabilities,
    bool useImapSmtpProtocol = true,
  }) {
    final scopes = <String>[];
    switch (provider) {
      case ProviderType.gmail:
        if (capabilities.contains(OAuthCapability.readProfile)) {
          scopes.addAll(['openid', 'email', 'profile']);
        }
        if (useImapSmtpProtocol &&
            (capabilities.contains(OAuthCapability.readMessages) ||
                capabilities.contains(OAuthCapability.modifyMailbox) ||
                capabilities.contains(OAuthCapability.sendMessages))) {
          // Gmail IMAP/SMTP SASL XOAUTH2 requires https://mail.google.com/.
          scopes.add('https://mail.google.com/');
        } else {
          if (capabilities.contains(OAuthCapability.readMessages)) {
            scopes.add('https://www.googleapis.com/auth/gmail.readonly');
          }
          if (capabilities.contains(OAuthCapability.modifyMailbox)) {
            scopes.add('https://www.googleapis.com/auth/gmail.modify');
          }
          if (capabilities.contains(OAuthCapability.sendMessages)) {
            scopes.add('https://www.googleapis.com/auth/gmail.send');
          }
        }
        if (capabilities.contains(OAuthCapability.syncContacts)) {
          scopes.add('https://www.googleapis.com/auth/contacts');
        }
        return scopes.toSet().join(' ');

      case ProviderType.outlook:
      case ProviderType.microsoft365:
        scopes.add('offline_access');
        if (capabilities.contains(OAuthCapability.readProfile)) {
          scopes.addAll(['openid', 'email', 'profile']);
        }
        if (useImapSmtpProtocol) {
          if (capabilities.contains(OAuthCapability.readMessages) ||
              capabilities.contains(OAuthCapability.modifyMailbox)) {
            scopes.add('https://outlook.office.com/IMAP.AccessAsUser.All');
          }
          if (capabilities.contains(OAuthCapability.sendMessages)) {
            scopes.add('https://outlook.office.com/SMTP.Send');
          }
        } else {
          if (capabilities.contains(OAuthCapability.readProfile)) {
            scopes.add('https://graph.microsoft.com/User.Read');
          }
          if (capabilities.contains(OAuthCapability.readMessages)) {
            scopes.add('https://graph.microsoft.com/Mail.Read');
          }
          if (capabilities.contains(OAuthCapability.modifyMailbox)) {
            scopes.add('https://graph.microsoft.com/Mail.ReadWrite');
          }
          if (capabilities.contains(OAuthCapability.sendMessages)) {
            scopes.add('https://graph.microsoft.com/Mail.Send');
          }
        }
        if (capabilities.contains(OAuthCapability.syncContacts)) {
          scopes.add('https://graph.microsoft.com/Contacts.ReadWrite');
        }
        return scopes.toSet().join(' ');

      case ProviderType.yahoo:
        return 'openid email profile mail-r mail-w';

      default:
        return '';
    }
  }

  static const _gmail = OAuthProviderDescriptor(
    providerType: ProviderType.gmail,
    displayName: 'Google',
    clientIdSettingKey: 'oauth.client_id.gmail',
    supportsOptionalClientSecret: false,
    authorizeEndpoint: 'https://accounts.google.com/o/oauth2/v2/auth',
    tokenEndpoint: 'https://oauth2.googleapis.com/token',
    userInfoEndpoint: 'https://www.googleapis.com/oauth2/v3/userinfo',
    scope: 'openid email profile https://mail.google.com/',
    extraAuthParams: {
      'access_type': 'offline',
      'prompt': 'consent',
    },
    defaultClientId: String.fromEnvironment(
      'GOOGLE_OAUTH_CLIENT_ID',
      defaultValue: '15520661871-qd28h9ed6lut363edad0nfiv3rt05m86.apps.googleusercontent.com',
    ),
  );

  static const _outlook = OAuthProviderDescriptor(
    providerType: ProviderType.outlook,
    displayName: 'Outlook.com',
    clientIdSettingKey: 'oauth.client_id.outlookcom',
    authorizeEndpoint: 'https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize',
    tokenEndpoint: 'https://login.microsoftonline.com/consumers/oauth2/v2.0/token',
    scope:
        'offline_access openid email profile https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send',
    defaultClientId: String.fromEnvironment('OUTLOOK_OAUTH_CLIENT_ID'),
  );

  static const _microsoft365 = OAuthProviderDescriptor(
    providerType: ProviderType.microsoft365,
    displayName: 'Microsoft 365',
    clientIdSettingKey: 'oauth.client_id.microsoft365',
    authorizeEndpoint: 'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
    tokenEndpoint: 'https://login.microsoftonline.com/common/oauth2/v2.0/token',
    scope:
        'offline_access openid email profile https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send',
    defaultClientId: String.fromEnvironment('MICROSOFT365_OAUTH_CLIENT_ID'),
  );

  static const _yahoo = OAuthProviderDescriptor(
    providerType: ProviderType.yahoo,
    displayName: 'Yahoo',
    clientIdSettingKey: 'oauth.client_id.yahoo',
    clientSecretVaultKey: 'oauth_client_secret.yahoo',
    supportsOptionalClientSecret: true,
    authorizeEndpoint: 'https://api.login.yahoo.com/oauth2/request_auth',
    tokenEndpoint: 'https://api.login.yahoo.com/oauth2/get_token',
    userInfoEndpoint: 'https://api.login.yahoo.com/openid/v1/userinfo',
    scope: 'openid email profile mail-r mail-w',
    defaultClientId: String.fromEnvironment('YAHOO_OAUTH_CLIENT_ID'),
  );

  static OAuthProviderDescriptor? descriptorFor(ProviderType provider) {
    switch (provider) {
      case ProviderType.gmail:
        return _gmail;
      case ProviderType.outlook:
        return _outlook;
      case ProviderType.microsoft365:
        return _microsoft365;
      case ProviderType.yahoo:
        return _yahoo;
      default:
        return null;
    }
  }

  static bool supportsOAuth(ProviderType provider) => descriptorFor(provider) != null;

  /// A non-empty saved ID is the user's explicit provider configuration and
  /// takes precedence over a build-time fallback.
  static const String _legacyDeletedGmailClientId =
      '837466522264-8nd86iofr6duusvjucb9clqcck0apkgo.apps.googleusercontent.com';

  static String resolveClientId(
    OAuthProviderDescriptor descriptor,
    Map<String, String> settings,
  ) {
    final savedId = (settings[descriptor.clientIdSettingKey] ?? '').trim();
    if (descriptor.providerType == ProviderType.gmail &&
        savedId == _legacyDeletedGmailClientId) {
      return descriptor.defaultClientId.trim();
    }
    return savedId.isNotEmpty ? savedId : descriptor.defaultClientId.trim();
  }

  static String resolveClientSecret(
    OAuthProviderDescriptor descriptor,
    String? vaultSecret,
  ) {
    if (!descriptor.supportsOptionalClientSecret) return '';
    final savedSecret = (vaultSecret ?? '').trim();
    return savedSecret.isNotEmpty
        ? savedSecret
        : descriptor.defaultClientSecret.trim();
  }

  static bool hasSavedClientIdOverride(
    OAuthProviderDescriptor descriptor,
    Map<String, String> settings,
  ) {
    final savedId = (settings[descriptor.clientIdSettingKey] ?? '').trim();
    if (descriptor.providerType == ProviderType.gmail &&
        savedId == _legacyDeletedGmailClientId) {
      return false;
    }
    final fallback = descriptor.defaultClientId.trim();
    return savedId.isNotEmpty && savedId != fallback;
  }

  /// Generates a 64-character URL-safe PKCE code verifier per RFC 7636.
  static String generateCodeVerifier([Random? rng]) {
    const charset = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~';
    final random = rng ?? Random.secure();
    return List.generate(64, (_) => charset[random.nextInt(charset.length)]).join();
  }

  /// Generates a random CSRF state string.
  static String generateState([Random? rng]) {
    final random = rng ?? Random.secure();
    final bytes = List<int>.generate(24, (_) => random.nextInt(256));
    return base64UrlEncode(bytes).replaceAll('=', '');
  }

  /// Computes RFC 7636 S256 PKCE code challenge: BASE64URL-ENCODE(SHA256(ASCII(verifier))) without padding.
  static String computeS256Challenge(String codeVerifier) {
    final hash = sha256Bytes(ascii.encode(codeVerifier));
    return base64UrlEncode(hash).replaceAll('=', '');
  }

  /// Pure-Dart RFC 6234 SHA-256 implementation (no external package required).
  static List<int> sha256Bytes(List<int> input) {
    const k = <int>[
      0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
      0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
      0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
      0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
      0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
      0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
      0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
      0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    int rotr(int x, int n) => ((x & 0xffffffff) >>> n) | ((x << (32 - n)) & 0xffffffff);

    final bitLen = input.length * 8;
    final padded = List<int>.from(input)..add(0x80);
    while ((padded.length % 64) != 56) {
      padded.add(0);
    }
    for (int shift = 56; shift >= 0; shift -= 8) {
      padded.add((bitLen >> shift) & 0xff);
    }

    int h0 = 0x6a09e667;
    int h1 = 0xbb67ae85;
    int h2 = 0x3c6ef372;
    int h3 = 0xa54ff53a;
    int h4 = 0x510e527f;
    int h5 = 0x9b05688c;
    int h6 = 0x1f83d9ab;
    int h7 = 0x5be0cd19;

    final w = List<int>.filled(64, 0);
    for (int offset = 0; offset < padded.length; offset += 64) {
      for (int i = 0; i < 16; i++) {
        final j = offset + i * 4;
        w[i] = ((padded[j] & 0xff) << 24) |
            ((padded[j + 1] & 0xff) << 16) |
            ((padded[j + 2] & 0xff) << 8) |
            (padded[j + 3] & 0xff);
      }
      for (int i = 16; i < 64; i++) {
        final s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ ((w[i - 15] & 0xffffffff) >>> 3);
        final s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ ((w[i - 2] & 0xffffffff) >>> 10);
        w[i] = (w[i - 16] + s0 + w[i - 7] + s1) & 0xffffffff;
      }

      int a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;
      for (int i = 0; i < 64; i++) {
        final s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        final ch = (e & f) ^ ((~e) & g);
        final temp1 = (h + s1 + ch + k[i] + w[i]) & 0xffffffff;
        final s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        final maj = (a & b) ^ (a & c) ^ (b & c);
        final temp2 = (s0 + maj) & 0xffffffff;

        h = g;
        g = f;
        f = e;
        e = (d + temp1) & 0xffffffff;
        d = c;
        c = b;
        b = a;
        a = (temp1 + temp2) & 0xffffffff;
      }

      h0 = (h0 + a) & 0xffffffff;
      h1 = (h1 + b) & 0xffffffff;
      h2 = (h2 + c) & 0xffffffff;
      h3 = (h3 + d) & 0xffffffff;
      h4 = (h4 + e) & 0xffffffff;
      h5 = (h5 + f) & 0xffffffff;
      h6 = (h6 + g) & 0xffffffff;
      h7 = (h7 + h) & 0xffffffff;
    }

    final out = <int>[];
    for (final hVal in [h0, h1, h2, h3, h4, h5, h6, h7]) {
      out.add((hVal >> 24) & 0xff);
      out.add((hVal >> 16) & 0xff);
      out.add((hVal >> 8) & 0xff);
      out.add(hVal & 0xff);
    }
    return out;
  }

  static bool _constantTimeEquals(String a, String b) {
    final aBytes = utf8.encode(a);
    final bBytes = utf8.encode(b);
    if (aBytes.length != bBytes.length) return false;
    var diff = 0;
    for (var i = 0; i < aBytes.length; i++) {
      diff |= aBytes[i] ^ bBytes[i];
    }
    return diff == 0;
  }

  static void _validateTokenEndpoint(String rawUrl) {
    final uri = Uri.tryParse(rawUrl);
    if (uri == null || !uri.hasScheme || !uri.hasAuthority) {
      throw Exception('Invalid OAuth token endpoint URL.');
    }
    if (uri.scheme == 'https') return;
    final host = uri.host.toLowerCase();
    if (uri.scheme == 'http' && (host == '127.0.0.1' || host == 'localhost' || host == '::1')) {
      return;
    }
    throw Exception('OAuth token endpoint must use HTTPS.');
  }

  static Map<String, dynamic>? _extractIdTokenClaims(String? idToken) {
    if (idToken == null || idToken.trim().isEmpty) return null;
    final parts = idToken.split('.');
    if (parts.length != 3) return null;
    try {
      final normalized = base64Url.normalize(parts[1]);
      final jsonStr = utf8.decode(base64Url.decode(normalized));
      final decoded = jsonDecode(jsonStr);
      if (decoded is Map<String, dynamic>) return decoded;
    } catch (_) {
      return null;
    }
    return null;
  }

  /// Launches the system browser to authenticate with the provider's OAuth 2.0
  /// authorization endpoint and exchanges the callback authorization code via PKCE.
  Future<OAuthSignInResult> authenticate({
    required ProviderType provider,
    required String clientId,
    String? clientSecret,
    String? loginHint,
    String? scopeOverride,
    OAuthProviderDescriptor? overrideDescriptor,
    OAuthCancellationToken? cancellationToken,
    Future<void> Function(Uri authorizeUri)? browserLauncher,
    Duration timeout = const Duration(minutes: 3),
  }) async {
    final descriptor = overrideDescriptor ?? descriptorFor(provider);
    if (descriptor == null) {
      throw Exception('OAuth 2.0 sign-in is not supported for ${provider.name}.');
    }

    final trimmedClientId = clientId.trim();
    if (trimmedClientId.isEmpty) {
      throw Exception(
        '${descriptor.displayName} OAuth 2.0 Desktop Client ID is not configured.',
      );
    }

    if (cancellationToken?.isCancelled == true) {
      throw const OAuthCancelledException();
    }

    _validateTokenEndpoint(descriptor.tokenEndpoint);

    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final redirectUri = 'http://127.0.0.1:${server.port}/oauth/callback/';
    final codeVerifier = generateCodeVerifier();
    final codeChallenge = computeS256Challenge(codeVerifier);
    final expectedState = generateState();
    final effectiveScope = (scopeOverride != null && scopeOverride.trim().isNotEmpty)
        ? scopeOverride.trim()
        : descriptor.scope;

    final queryParams = <String, String>{
      'client_id': trimmedClientId,
      'redirect_uri': redirectUri,
      'response_type': 'code',
      'scope': effectiveScope,
      'code_challenge': codeChallenge,
      'code_challenge_method': 'S256',
      'state': expectedState,
      if (loginHint != null && loginHint.trim().contains('@')) 'login_hint': loginHint.trim(),
      ...descriptor.extraAuthParams,
    };

    final authUri = Uri.parse(descriptor.authorizeEndpoint).replace(queryParameters: queryParams);
    final codeCompleter = Completer<String>();
    final codeFuture = codeCompleter.future.timeout(
      timeout,
      onTimeout: () => throw TimeoutException('OAuth browser sign-in timed out.'),
    );
    // Attach an early error observer so callbacks finishing before browserLauncher returns
    // do not trigger unhandled-zone exceptions.
    codeFuture.ignore();

    if (cancellationToken != null) {
      cancellationToken.onCancel.then((_) {
        if (!codeCompleter.isCompleted) {
          codeCompleter.completeError(const OAuthCancelledException());
        }
      });
    }

    var callbackConsumed = false;
    late final StreamSubscription<HttpRequest> sub;
    sub = server.listen((HttpRequest req) async {
      try {
        if (req.method.toUpperCase() != 'GET') {
          req.response.statusCode = HttpStatus.methodNotAllowed;
          await req.response.close();
          return;
        }

        if (req.uri.path != '/oauth/callback/' && req.uri.path != '/oauth/callback') {
          req.response.statusCode = HttpStatus.notFound;
          await req.response.close();
          return;
        }

        if (callbackConsumed || codeCompleter.isCompleted) {
          req.response
            ..statusCode = HttpStatus.conflict
            ..headers.contentType = ContentType.html
            ..write(_buildResultHtml(
              success: false,
              title: 'Authorization callback already processed',
              message: 'This OAuth callback has already been used or expired. Return to CELESTIAL Mail.',
            ));
          await req.response.close();
          return;
        }

        final params = req.uri.queryParameters;
        final err = params['error'];
        final errDesc = params['error_description'];
        final state = params['state'];
        final code = params['code'];

        if (state == null || state.isEmpty || !_constantTimeEquals(state, expectedState)) {
          callbackConsumed = true;
          req.response
            ..statusCode = HttpStatus.badRequest
            ..headers.contentType = ContentType.html
            ..write(_buildResultHtml(
              success: false,
              title: 'Invalid OAuth callback',
              message: 'Security state mismatch or missing state parameter.',
            ));
          await req.response.close();
          if (!codeCompleter.isCompleted) {
            codeCompleter.completeError(Exception('Invalid OAuth callback state.'));
          }
          return;
        }

        if (err != null && err.isNotEmpty) {
          callbackConsumed = true;
          final friendlyErr = _formatCallbackError(descriptor, err, errDesc);
          req.response
            ..statusCode = HttpStatus.ok
            ..headers.contentType = ContentType.html
            ..write(_buildResultHtml(
              success: false,
              title: '${descriptor.displayName} sign-in blocked or canceled',
              message: friendlyErr,
            ));
          await req.response.close();
          if (!codeCompleter.isCompleted) {
            codeCompleter.completeError(Exception(friendlyErr));
          }
          return;
        }

        if (code == null || code.trim().isEmpty) {
          callbackConsumed = true;
          req.response
            ..statusCode = HttpStatus.badRequest
            ..headers.contentType = ContentType.html
            ..write(_buildResultHtml(
              success: false,
              title: 'Invalid OAuth callback',
              message: 'Missing authorization code in callback.',
            ));
          await req.response.close();
          if (!codeCompleter.isCompleted) {
            codeCompleter.completeError(Exception('Invalid OAuth callback: missing authorization code.'));
          }
          return;
        }

        callbackConsumed = true;
        req.response
          ..statusCode = HttpStatus.ok
          ..headers.contentType = ContentType.html
          ..write(_buildResultHtml(
            success: true,
            title: '${descriptor.displayName} authorization received',
            message: 'You can return to CELESTIAL Mail now.',
          ));
        await req.response.close();
        if (!codeCompleter.isCompleted) {
          codeCompleter.complete(code);
        }
      } catch (e) {
        if (!codeCompleter.isCompleted) {
          codeCompleter.completeError(e);
        }
      }
    });

    try {
      if (browserLauncher != null) {
        await browserLauncher(authUri);
      } else {
        await _openSystemBrowser(authUri);
      }

      final code = await codeFuture;

      if (cancellationToken?.isCancelled == true) {
        throw const OAuthCancelledException();
      }

      final effectiveSecret = descriptor.supportsOptionalClientSecret &&
              clientSecret != null &&
              clientSecret.trim().isNotEmpty
          ? clientSecret.trim()
          : null;

      final tokenResponse = await _exchangeCodeForTokens(
        tokenEndpoint: descriptor.tokenEndpoint,
        clientId: trimmedClientId,
        clientSecret: provider == ProviderType.gmail ? null : (effectiveSecret),
        code: code,
        codeVerifier: codeVerifier,
        redirectUri: redirectUri,
      );

      final grantedScope = (tokenResponse['scope'] as String?)?.trim() ?? '';
      if ((provider == ProviderType.outlook || provider == ProviderType.microsoft365) &&
          effectiveScope.toLowerCase().contains('imap.accessasuser.all') &&
          grantedScope.isNotEmpty &&
          !grantedScope.toLowerCase().contains('imap.accessasuser.all')) {
        throw Exception(
          'Microsoft did not grant the IMAP.AccessAsUser.All permission in the access token '
          '(granted scopes: $grantedScope). In Azure App Registration -> API permissions, '
          'ensure Office 365 Exchange Online -> IMAP.AccessAsUser.All and SMTP.Send are configured, then reconnect.',
        );
      }

      String? resolvedEmail = loginHint?.trim().isNotEmpty == true ? loginHint!.trim() : null;
      String? resolvedName;

      final idClaims = _extractIdTokenClaims(tokenResponse['id_token'] as String?);
      if (idClaims != null) {
        final claimEmail = (idClaims['email'] ?? idClaims['preferred_username'] ?? idClaims['upn']) as String?;
        if (claimEmail != null && claimEmail.trim().contains('@')) {
          resolvedEmail ??= claimEmail.trim();
        }
        final claimName = idClaims['name'] as String?;
        if (claimName != null && claimName.trim().isNotEmpty) {
          resolvedName = claimName.trim();
        }
      }

      if (descriptor.userInfoEndpoint != null &&
          descriptor.userInfoEndpoint!.isNotEmpty &&
          (resolvedEmail == null || resolvedName == null)) {
        final profile = await _tryFetchUserInfo(
          descriptor.userInfoEndpoint!,
          tokenResponse['access_token'] as String,
        );
        if (profile != null) {
          final profileEmail = profile['email'] as String?;
          if (resolvedEmail == null && profileEmail != null && profileEmail.trim().isNotEmpty) {
            resolvedEmail = profileEmail.trim();
          }
          final profileName = profile['name'] as String?;
          if (resolvedName == null && profileName != null && profileName.trim().isNotEmpty) {
            resolvedName = profileName.trim();
          }
        }
      }

      final expiresIn = (tokenResponse['expires_in'] as num?)?.toInt() ?? 3600;
      final expiresAt = DateTime.now().toUtc().millisecondsSinceEpoch ~/ 1000 + expiresIn;

      return OAuthSignInResult(
        accessToken: tokenResponse['access_token'] as String,
        refreshToken: tokenResponse['refresh_token'] as String?,
        expiresAtSeconds: expiresAt,
        tokenEndpoint: descriptor.tokenEndpoint,
        clientId: trimmedClientId,
        clientSecret: provider == ProviderType.gmail ? null : (effectiveSecret),
        email: resolvedEmail,
        displayName: resolvedName,
      );
    } finally {
      await sub.cancel();
      await server.close(force: true);
    }
  }

  String _formatCallbackError(
    OAuthProviderDescriptor descriptor,
    String err,
    String? errDesc,
  ) {
    final lower = err.toLowerCase();
    final descLower = (errDesc ?? '').toLowerCase();
    if (descriptor.providerType == ProviderType.outlook ||
        descriptor.providerType == ProviderType.microsoft365) {
      if (descLower.contains('aadsts50020')) {
        return 'Microsoft account is not in the configured tenant (AADSTS50020). Ensure your Microsoft app registration supports both organizational and personal accounts.';
      }
      if (descLower.contains('aadsts65001') || lower == 'consent_required' || lower == 'interaction_required') {
        return 'Microsoft requires user or administrator consent for mail permissions (${errDesc ?? err}).';
      }
      if (descLower.contains('aadsts700016')) {
        return 'Microsoft application (client) ID was not found in the selected tenant (${errDesc ?? err}).';
      }
    }
    if (lower == 'access_denied') {
      if (descriptor.providerType == ProviderType.gmail) {
        return 'Google blocked authorization (403 access_denied). If your Google Cloud OAuth consent screen is in Testing mode, add your Gmail address under Google Cloud Console -> Google Auth Platform -> Audience -> Test users, or use App Password (Manual) mode.';
      }
      return '${descriptor.displayName} OAuth access was denied (${errDesc ?? err}).';
    }
    return '${descriptor.displayName} OAuth failed: ${errDesc ?? err}';
  }

  Future<Map<String, dynamic>> _exchangeCodeForTokens({
    required String tokenEndpoint,
    required String clientId,
    String? clientSecret,
    required String code,
    required String codeVerifier,
    required String redirectUri,
  }) async {
    _validateTokenEndpoint(tokenEndpoint);
    final client = HttpClient();
    client.connectionTimeout = const Duration(seconds: 20);
    try {
      final request = await client.postUrl(Uri.parse(tokenEndpoint));
      request.headers.contentType = ContentType('application', 'x-www-form-urlencoded', charset: 'utf-8');
      request.headers.set('Accept', 'application/json');

      final body = {
        'client_id': clientId,
        if (clientSecret != null && clientSecret.isNotEmpty) 'client_secret': clientSecret,
        'code': code,
        'code_verifier': codeVerifier,
        'redirect_uri': redirectUri,
        'grant_type': 'authorization_code',
      }.entries.map((e) => '${Uri.encodeQueryComponent(e.key)}=${Uri.encodeQueryComponent(e.value)}').join('&');

      request.write(body);
      final response = await request.close();
      final responseText = await response.transform(utf8.decoder).join();
      Map<String, dynamic> decoded;
      try {
        final parsed = jsonDecode(responseText);
        if (parsed is! Map<String, dynamic>) {
          throw const FormatException('Expected JSON object');
        }
        decoded = parsed;
      } catch (_) {
        throw Exception(
          'OAuth token exchange failed (HTTP ${response.statusCode}): provider returned non-JSON response.',
        );
      }

      if (response.statusCode < 200 || response.statusCode >= 300) {
        final errCode = (decoded['error'] ?? 'http_${response.statusCode}').toString();
        final errDesc = (decoded['error_description'] ?? decoded['error'] ?? 'HTTP ${response.statusCode}').toString();
        throw Exception('OAuth token exchange failed (HTTP ${response.statusCode}, $errCode): $errDesc');
      }

      final accessToken = decoded['access_token'] as String?;
      if (accessToken == null || accessToken.isEmpty) {
        throw Exception('OAuth provider did not return an access token.');
      }

      return decoded;
    } finally {
      client.close(force: true);
    }
  }

  Future<Map<String, dynamic>?> _tryFetchUserInfo(String endpoint, String accessToken) async {
    final client = HttpClient();
    client.connectionTimeout = const Duration(seconds: 10);
    try {
      final request = await client.getUrl(Uri.parse(endpoint));
      request.headers.set('Authorization', 'Bearer $accessToken');
      request.headers.set('Accept', 'application/json');
      final response = await request.close();
      if (response.statusCode < 200 || response.statusCode >= 300) return null;
      final body = await response.transform(utf8.decoder).join();
      return jsonDecode(body) as Map<String, dynamic>;
    } catch (_) {
      return null;
    } finally {
      client.close(force: true);
    }
  }

  Future<void> _openSystemBrowser(Uri uri) async {
    try {
      final launched = await launchUrl(uri, mode: LaunchMode.externalApplication);
      if (launched) return;
    } catch (_) {
      // Fall back to Win32 ShellExecuteW on Windows if url_launcher is unavailable (e.g. unit tests)
    }

    if (Platform.isWindows) {
      final shell32 = DynamicLibrary.open('shell32.dll');
      final shellExecute = shell32.lookupFunction<_ShellExecuteWC, _ShellExecuteWDart>('ShellExecuteW');
      final opPtr = 'open'.toNativeUtf16();
      final urlPtr = uri.toString().toNativeUtf16();
      try {
        final result = shellExecute(nullptr, opPtr, urlPtr, nullptr, nullptr, 1);
        if (result <= 32) {
          throw Exception('Windows could not open the browser (ShellExecuteW error $result).');
        }
        return;
      } finally {
        calloc.free(opPtr);
        calloc.free(urlPtr);
      }
    }
    throw UnsupportedError('Could not launch system browser for OAuth sign-in.');
  }

  String _buildResultHtml({required bool success, required String title, required String message}) {
    final accent = success ? '#38bdf8' : '#f87171';
    return '''
<!doctype html>
<html>
<head>
  <meta charset="utf-8" />
  <title>CELESTIAL Mail — $title</title>
  <style>
    body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: #0b132b; color: #e2e8f0; display:flex; align-items:center; justify-content:center; min-height:100vh; margin:0; }
    .card { background:#111c3a; border:1px solid rgba(255,255,255,0.12); border-radius:16px; padding:32px; max-width:440px; text-align:center; box-shadow:0 20px 50px rgba(0,0,0,0.45); }
    .badge { display:inline-block; width:12px; height:12px; border-radius:999px; background:$accent; margin-bottom:12px; }
    h1 { font-size:20px; margin:0 0 10px 0; }
    p { color:#94a3b8; font-size:14px; line-height:1.5; margin:0; }
  </style>
</head>
<body>
  <div class="card">
    <div class="badge"></div>
    <h1>${const HtmlEscape().convert(title)}</h1>
    <p>${const HtmlEscape().convert(message)}</p>
  </div>
</body>
</html>
''';
  }
}
