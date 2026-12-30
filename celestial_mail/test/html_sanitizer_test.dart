import 'package:material_ui/material_ui.dart';
import 'package:flutter_html/flutter_html.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:celestial_mail/core/html/html_sanitizer.dart';

void main() {
  testWidgets(
    'HtmlSanitizer strips @media/@font-face/pseudo-selectors and unsafe box sizes so flutter_html renders cleanly',
    (WidgetTester tester) async {
      const spotifyLikeHtml = '''
<!DOCTYPE html>
<html>
<head>
<style>
  @font-face { font-family: Circular; src: url(https://cdn.example.com/font.woff2); }
  @media only screen and (max-width: 600px) {
    .container { width: 100% !important; }
    table tr:nth-child(2n+1) td { padding: 8px; }
  }
  .btn:hover { background: var(--accent); }
  .title { color: #111111; font-size: 18px; }
</style>
</head>
<body>
  <table style="width: 800px; min-width: 600px; margin: 0 300px;">
    <tr>
      <td style="width: 700px; margin-left: 250px;">
        <div class="title" style="color: #222; --x: 1; padding: calc(4px + 4px);">471681 - Your Spotify login code</div>
      </td>
    </tr>
  </table>
  <img src="https://cdn.example.com/logo.png?a=1&amp;b=2" alt="Spotify" />
</body>
</html>
''';

      final blocked = HtmlSanitizer.sanitize(
        spotifyLikeHtml,
        blockRemoteImages: true,
      );
      expect(
        blocked,
        contains('data-blocked-src="https://cdn.example.com/logo.png?a=1&b=2"'),
      );
      expect(blocked, isNot(contains('@media')));
      expect(blocked, isNot(contains('@font-face')));
      expect(blocked, isNot(contains(':nth-child')));
      expect(blocked, isNot(contains('min-width')));
      expect(blocked, isNot(contains('margin-left')));

      final unblocked = HtmlSanitizer.sanitize(
        spotifyLikeHtml,
        blockRemoteImages: false,
      );
      expect(
        unblocked,
        contains('src="https://cdn.example.com/logo.png?a=1&b=2"'),
      );
      expect(HtmlSanitizer.hasRemoteImages(spotifyLikeHtml), isTrue);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: 360,
              child: SingleChildScrollView(
                child: Html(
                  data: blocked,
                  onCssParseError: (css, messages) => '',
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
      expect(
        find.byWidgetPredicate(
          (w) =>
              (w is Text &&
                  (w.data ?? '').contains('471681 - Your Spotify login code')) ||
              (w is RichText &&
                  w.text.toPlainText().contains('471681 - Your Spotify login code')),
        ),
        findsAtLeastNWidgets(1),
      );
    },
  );

  testWidgets(
    'HtmlSanitizer flattens deeply nested marketing tables so flutter_html does not StackOverflow',
    (WidgetTester tester) async {
      final open = List.filled(45, '<table><tbody><tr><td>').join();
      final close = List.filled(45, '</td></tr></tbody></table>').join();
      final deepHtml =
          '$open<p>Deep Freelancer Digest Item</p><a href="https://example.com/bid">Bid now</a>$close';

      final sanitized = HtmlSanitizer.sanitize(
        deepHtml,
        blockRemoteImages: true,
      );
      expect(sanitized, contains('Deep Freelancer Digest Item'));
      expect(sanitized, contains('Bid now'));

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: 360,
              child: SingleChildScrollView(
                child: Html(
                  data: sanitized,
                  onCssParseError: (css, messages) => '',
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
    },
  );
}
