class HtmlSanitizer {
  static final RegExp _dangerousTags = RegExp(
    r'<\s*(script|iframe|object|embed|applet|form|meta|link|base)[^>]*>[\s\S]*?<\s*/\s*\1\s*>|<\s*(script|iframe|object|embed|applet|meta|link|base)[^>]*/?\s*>',
    caseSensitive: false,
  );
  static final RegExp _eventHandlers = RegExp(
    r'''\s+on[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)''',
    caseSensitive: false,
  );
  static final RegExp _jsUrls = RegExp(
    r'''(href|src)\s*=\s*(['"])\s*javascript:[^'"]*\2''',
    caseSensitive: false,
  );
  static final RegExp _trackingPixel = RegExp(
    r'''<img\b[^>]*(width\s*=\s*['"]?[01]['"]?[^>]*height\s*=\s*['"]?[01]['"]?|height\s*=\s*['"]?[01]['"]?[^>]*width\s*=\s*['"]?[01]['"]?)[^>]*>''',
    caseSensitive: false,
  );
  static final RegExp _remoteImgSrc = RegExp(
    r'''(<img\b[^>]*?)\ssrc\s*=\s*(['"])(https?:\/\/[^'"]+)\2''',
    caseSensitive: false,
  );

  static String sanitize(
    String rawHtml, {
    required bool blockRemoteImages,
    bool blockTracking = true,
  }) {
    var html = rawHtml;
    html = html.replaceAll(_dangerousTags, '');
    html = html.replaceAll(_eventHandlers, '');
    html = html.replaceAll(_jsUrls, r'$1=$2#$2');
    if (blockTracking) {
      html = html.replaceAll(_trackingPixel, '');
    }
    if (blockRemoteImages) {
      html = html.replaceAllMapped(
        _remoteImgSrc,
        (m) => '${m.group(1)} alt="[Remote image blocked]" data-blocked-src=${m.group(2)}${m.group(3)}${m.group(2)}',
      );
    }
    return html;
  }
}
