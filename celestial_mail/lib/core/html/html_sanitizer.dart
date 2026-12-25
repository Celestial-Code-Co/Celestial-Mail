import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:html/dom.dart' as dom;
import 'package:html/parser.dart' as html_parser;

import '../models/email_message.dart';

class SanitizedHtmlResult {
  final String html;
  final int trackingPixelsBlocked;
  final int remoteImagesBlocked;
  final List<String> suspiciousLinks;

  const SanitizedHtmlResult({
    required this.html,
    this.trackingPixelsBlocked = 0,
    this.remoteImagesBlocked = 0,
    this.suspiciousLinks = const [],
  });
}

class _RgbaColor {
  final int r;
  final int g;
  final int b;
  final double a;

  const _RgbaColor(this.r, this.g, this.b, [this.a = 1.0]);

  double get relativeLuminance {
    double linearize(int channel) {
      final srgb = channel / 255.0;
      return srgb <= 0.03928
          ? srgb / 12.92
          : math.pow((srgb + 0.055) / 1.055, 2.4).toDouble();
    }

    return 0.2126 * linearize(r) +
        0.7152 * linearize(g) +
        0.0722 * linearize(b);
  }

  /// Returns (hue [0..360), saturation [0..1], lightness [0..1]).
  (double, double, double) toHsl() {
    final rf = r / 255.0;
    final gf = g / 255.0;
    final bf = b / 255.0;
    final maxVal = math.max(rf, math.max(gf, bf));
    final minVal = math.min(rf, math.min(gf, bf));
    final l = (maxVal + minVal) / 2.0;
    if (maxVal == minVal) {
      return (0.0, 0.0, l);
    }
    final d = maxVal - minVal;
    final s = l > 0.5 ? d / (2.0 - maxVal - minVal) : d / (maxVal + minVal);
    double h;
    if (maxVal == rf) {
      h = (gf - bf) / d + (gf < bf ? 6.0 : 0.0);
    } else if (maxVal == gf) {
      h = (bf - rf) / d + 2.0;
    } else {
      h = (rf - gf) / d + 4.0;
    }
    h *= 60.0;
    return (h, s, l);
  }

  static _RgbaColor fromHsl(double h, double s, double l, [double a = 1.0]) {
    if (s <= 0.0) {
      final v = (l.clamp(0.0, 1.0) * 255).round();
      return _RgbaColor(v, v, v, a);
    }
    double hue2rgb(double p, double q, double t) {
      var tt = t;
      if (tt < 0) tt += 1;
      if (tt > 1) tt -= 1;
      if (tt < 1 / 6) return p + (q - p) * 6 * tt;
      if (tt < 1 / 2) return q;
      if (tt < 2 / 3) return p + (q - p) * (2 / 3 - tt) * 6;
      return p;
    }

    final q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    final p = 2 * l - q;
    final hk = (h % 360) / 360.0;
    final r = (hue2rgb(p, q, hk + 1 / 3) * 255).round().clamp(0, 255);
    final g = (hue2rgb(p, q, hk) * 255).round().clamp(0, 255);
    final b = (hue2rgb(p, q, hk - 1 / 3) * 255).round().clamp(0, 255);
    return _RgbaColor(r, g, b, a);
  }

  String toCssHexOrRgba() {
    if (a <= 0.005) return 'transparent';
    if (a >= 0.995) {
      String hex(int v) => v.toRadixString(16).padLeft(2, '0');
      return '#${hex(r)}${hex(g)}${hex(b)}';
    }
    return 'rgba($r, $g, $b, ${a.toStringAsFixed(2)})';
  }
}

class HtmlSanitizer {
  static final RegExp _remoteImgSrc = RegExp(
    r'''(<img\b[^>]*?)\ssrc\s*=\s*(?:(['"])\s*((?:https?:)?\/\/[^'"]*?)\s*\2|((?:https?:)?\/\/[^\s>]+))''',
    caseSensitive: false,
  );
  static final RegExp _urlFunctionPattern = RegExp(
    r'url\s*\([^)]*\)',
    caseSensitive: false,
  );
  static final RegExp _cssCalcPattern = RegExp(
    r'\b(?:var|calc|clamp|env|min|max|expression)\s*\(',
    caseSensitive: false,
  );

  static const Set<String> _blockedElements = {
    'script',
    'iframe',
    'frame',
    'frameset',
    'object',
    'embed',
    'applet',
    'form',
    'input',
    'textarea',
    'select',
    'option',
    'svg',
    'math',
    'canvas',
    'video',
    'audio',
    'source',
    'track',
    'meta',
    'link',
    'base',
    'title',
    'noscript',
    'template',
    'dialog',
  };

  static const Map<String, _RgbaColor> _namedColors = {
    'transparent': _RgbaColor(0, 0, 0, 0.0),
    'black': _RgbaColor(0, 0, 0),
    'white': _RgbaColor(255, 255, 255),
    'gray': _RgbaColor(128, 128, 128),
    'grey': _RgbaColor(128, 128, 128),
    'silver': _RgbaColor(192, 192, 192),
    'lightgray': _RgbaColor(211, 211, 211),
    'lightgrey': _RgbaColor(211, 211, 211),
    'darkgray': _RgbaColor(169, 169, 169),
    'darkgrey': _RgbaColor(169, 169, 169),
    'dimgray': _RgbaColor(105, 105, 105),
    'dimgrey': _RgbaColor(105, 105, 105),
    'whitesmoke': _RgbaColor(245, 245, 245),
    'snow': _RgbaColor(255, 250, 250),
    'ghostwhite': _RgbaColor(248, 248, 255),
    'aliceblue': _RgbaColor(240, 248, 255),
    'ivory': _RgbaColor(255, 255, 240),
    'beige': _RgbaColor(245, 245, 220),
    'linen': _RgbaColor(250, 240, 230),
    'seashell': _RgbaColor(255, 245, 238),
    'gainsboro': _RgbaColor(220, 220, 220),
    'red': _RgbaColor(255, 0, 0),
    'darkred': _RgbaColor(139, 0, 0),
    'crimson': _RgbaColor(220, 20, 60),
    'orange': _RgbaColor(255, 165, 0),
    'yellow': _RgbaColor(255, 255, 0),
    'lightyellow': _RgbaColor(255, 255, 224),
    'green': _RgbaColor(0, 128, 0),
    'darkgreen': _RgbaColor(0, 100, 0),
    'lime': _RgbaColor(0, 255, 0),
    'teal': _RgbaColor(0, 128, 128),
    'cyan': _RgbaColor(0, 255, 255),
    'aqua': _RgbaColor(0, 255, 255),
    'blue': _RgbaColor(0, 0, 255),
    'navy': _RgbaColor(0, 0, 128),
    'darkblue': _RgbaColor(0, 0, 139),
    'royalblue': _RgbaColor(65, 105, 225),
    'steelblue': _RgbaColor(70, 130, 180),
    'skyblue': _RgbaColor(135, 206, 235),
    'lightblue': _RgbaColor(173, 216, 230),
    'indigo': _RgbaColor(75, 0, 130),
    'purple': _RgbaColor(128, 0, 128),
    'magenta': _RgbaColor(255, 0, 255),
    'pink': _RgbaColor(255, 192, 203),
    'brown': _RgbaColor(165, 42, 42),
    'maroon': _RgbaColor(128, 0, 0),
    'olive': _RgbaColor(128, 128, 0),
  };

  /// Unescapes HTML entities inside URLs (such as `&amp;` in tracking/CDN links)
  /// and upgrades protocol-relative `//host/...` URLs to `https://host/...`.
  static String normalizeRemoteUrl(String rawUrl) {
    var cleaned = rawUrl
        .trim()
        .replaceAll('&amp;', '&')
        .replaceAll('&#38;', '&')
        .replaceAll('&#x26;', '&');
    if (cleaned.startsWith('//')) {
      cleaned = 'https:$cleaned';
    }
    return cleaned;
  }

  /// Returns true when [rawHtml] contains any remote `http(s)://` or `//` `<img src>`.
  static bool hasRemoteImages(String rawHtml) {
    if (rawHtml.isEmpty) return false;
    return _remoteImgSrc.hasMatch(rawHtml);
  }

  /// Returns true if [sanitizedHtml] renders visible text, images, tables, or rules.
  static bool hasVisibleContent(String sanitizedHtml) {
    if (sanitizedHtml.trim().isEmpty) return false;
    try {
      final doc = html_parser.parse(sanitizedHtml);
      final body = doc.body;
      if (body == null) return false;
      if (body.text.trim().isNotEmpty) return true;
      return body.querySelector('img, table, hr') != null;
    } catch (_) {
      return sanitizedHtml.trim().isNotEmpty;
    }
  }

  static _RgbaColor? _parseCssColor(String raw) {
    var v = raw.trim().toLowerCase();
    if (v.isEmpty) return null;
    v = v.replaceAll(RegExp(r'\s*!important\s*$'), '').trim();

    final named = _namedColors[v];
    if (named != null) return named;

    if (v.startsWith('#')) {
      final hex = v.substring(1);
      if (hex.length == 3) {
        final r = int.tryParse('${hex[0]}${hex[0]}', radix: 16);
        final g = int.tryParse('${hex[1]}${hex[1]}', radix: 16);
        final b = int.tryParse('${hex[2]}${hex[2]}', radix: 16);
        if (r != null && g != null && b != null) return _RgbaColor(r, g, b);
      } else if (hex.length == 4) {
        final r = int.tryParse('${hex[0]}${hex[0]}', radix: 16);
        final g = int.tryParse('${hex[1]}${hex[1]}', radix: 16);
        final b = int.tryParse('${hex[2]}${hex[2]}', radix: 16);
        final a = int.tryParse('${hex[3]}${hex[3]}', radix: 16);
        if (r != null && g != null && b != null && a != null) {
          return _RgbaColor(r, g, b, a / 255.0);
        }
      } else if (hex.length == 6) {
        final r = int.tryParse(hex.substring(0, 2), radix: 16);
        final g = int.tryParse(hex.substring(2, 4), radix: 16);
        final b = int.tryParse(hex.substring(4, 6), radix: 16);
        if (r != null && g != null && b != null) return _RgbaColor(r, g, b);
      } else if (hex.length == 8) {
        final r = int.tryParse(hex.substring(0, 2), radix: 16);
        final g = int.tryParse(hex.substring(2, 4), radix: 16);
        final b = int.tryParse(hex.substring(4, 6), radix: 16);
        final a = int.tryParse(hex.substring(6, 8), radix: 16);
        if (r != null && g != null && b != null && a != null) {
          return _RgbaColor(r, g, b, a / 255.0);
        }
      }
      return null;
    }

    final rgbMatch = RegExp(
      r'^rgba?\(\s*(\d{1,3})\s*[,\s]\s*(\d{1,3})\s*[,\s]\s*(\d{1,3})(?:\s*[,/]\s*([\d.]+%?))?\s*\)$',
    ).firstMatch(v);
    if (rgbMatch != null) {
      final r = int.tryParse(rgbMatch.group(1)!)?.clamp(0, 255);
      final g = int.tryParse(rgbMatch.group(2)!)?.clamp(0, 255);
      final b = int.tryParse(rgbMatch.group(3)!)?.clamp(0, 255);
      if (r == null || g == null || b == null) return null;
      double a = 1.0;
      final rawA = rgbMatch.group(4);
      if (rawA != null) {
        if (rawA.endsWith('%')) {
          a = ((double.tryParse(rawA.substring(0, rawA.length - 1)) ?? 100) /
                  100.0)
              .clamp(0.0, 1.0);
        } else {
          a = (double.tryParse(rawA) ?? 1.0).clamp(0.0, 1.0);
        }
      }
      return _RgbaColor(r, g, b, a);
    }

    return null;
  }

  static _RgbaColor? _extractBackgroundColorFromShorthand(String value) {
    final cleaned = value.replaceAll(_urlFunctionPattern, ' ').trim();
    if (cleaned.isEmpty) return null;
    final fnMatch = RegExp(r'rgba?\([^)]+\)', caseSensitive: false)
        .firstMatch(cleaned);
    if (fnMatch != null) {
      final c = _parseCssColor(fnMatch.group(0)!);
      if (c != null) return c;
    }
    for (final token in cleaned.split(RegExp(r'\s+'))) {
      final c = _parseCssColor(token);
      if (c != null) return c;
    }
    return null;
  }

  /// Adapts light/white email background colors for Celestial's dark reading pane
  /// while preserving intentional brand buttons, badges, and dark cards.
  static _RgbaColor _adaptBackgroundForDarkMode(
    _RgbaColor color, {
    required bool isOuterCanvas,
  }) {
    if (color.a <= 0.01) return color;
    final (h, s, l) = color.toHsl();

    if (isOuterCanvas && l >= 0.58) {
      return const _RgbaColor(0, 0, 0, 0.0);
    }

    // Pure or near-white neutral surfaces -> transparent so they merge cleanly
    // into the dark reading pane without glaring white boxes.
    if (s <= 0.14 && l >= 0.86) {
      return const _RgbaColor(0, 0, 0, 0.0);
    }

    // Soft light-gray cards, quote blocks, table headers -> elevated dark graphite
    if (s <= 0.14 && l >= 0.60) {
      final mappedL = 0.16 + ((1.0 - l) * 0.14);
      return _RgbaColor.fromHsl(h, s, mappedL.clamp(0.14, 0.24), color.a);
    }

    // Pastel / light tinted callouts (e.g., #EFF6FF, #FEF3C7, #DCFCE7)
    if (l >= 0.66) {
      final darkL = (0.17 + (1.0 - l) * 0.16).clamp(0.16, 0.26);
      final darkS = (s * 0.62).clamp(0.18, 0.58);
      return _RgbaColor.fromHsl(h, darkS, darkL, color.a);
    }

    return color;
  }

  /// Adapts dark foreground text colors when sitting on a dark or transparent
  /// background in dark mode, while keeping dark text intact over preserved
  /// bright buttons/badges (e.g. yellow/cyan CTAs).
  static _RgbaColor _adaptForegroundForDarkMode(
    _RgbaColor color, {
    required double bgLuminance,
  }) {
    if (color.a <= 0.01) return color;
    // If sitting on an intentionally preserved bright background, keep contrast.
    if (bgLuminance >= 0.34) {
      if (color.relativeLuminance >= 0.45) {
        return const _RgbaColor(24, 24, 27);
      }
      return color;
    }

    final (h, s, l) = color.toHsl();
    // Neutral blacks and dark grays -> Apple dark-mode text hierarchy
    if (s <= 0.15) {
      if (l < 0.22) return _RgbaColor(245, 245, 247, color.a);
      if (l < 0.38) return _RgbaColor(216, 216, 222, color.a);
      if (l < 0.54) return _RgbaColor(174, 174, 178, color.a);
      return color;
    }

    // Colored dark text (navy links, dark green headings, etc.) -> lift lightness
    if (l < 0.54) {
      final liftedL = (0.76 - l * 0.22).clamp(0.62, 0.78);
      final liftedS = math.max(s, 0.55).clamp(0.0, 0.88);
      return _RgbaColor.fromHsl(h, liftedS, liftedL, color.a);
    }

    return color;
  }

  static _RgbaColor _adaptBorderForDarkMode(_RgbaColor color) {
    if (color.a <= 0.01) return color;
    final (h, s, l) = color.toHsl();
    if (s <= 0.12) {
      if (l < 0.22 || l > 0.86) {
        return _RgbaColor(62, 62, 70, color.a);
      }
    }
    return color;
  }

  static String _cleanCssStylesheet(
    String rawCss, {
    required bool adaptDarkTheme,
  }) {
    var css = rawCss.replaceAll(RegExp(r'/\*[\s\S]*?\*/'), ' ');
    css = css.replaceAll(
      RegExp(r'@(?:charset|import|namespace)\b[^;]*;', caseSensitive: false),
      ' ',
    );

    final out = StringBuffer();
    int i = 0;
    final len = css.length;
    while (i < len) {
      while (i < len && css.codeUnitAt(i) <= 32) {
        i++;
      }
      if (i >= len) break;

      final openIdx = css.indexOf('{', i);
      if (openIdx == -1) break;
      final header = css.substring(i, openIdx).trim();

      int depth = 1;
      int j = openIdx + 1;
      while (j < len && depth > 0) {
        final ch = css.codeUnitAt(j);
        if (ch == 0x7B) {
          depth++;
        } else if (ch == 0x7D) {
          depth--;
        }
        j++;
      }
      if (depth != 0) break;

      final body = css.substring(openIdx + 1, j - 1);
      i = j;

      if (header.isEmpty || header.startsWith('@')) continue;
      if (header.contains('(') ||
          header.contains('[') ||
          header.contains(':') ||
          header.contains('{') ||
          header.contains('}')) {
        continue;
      }

      final lowerHeader = header.toLowerCase();
      final isOuterCanvas = lowerHeader == 'body' || lowerHeader == 'html';
      final (cleanBody, _) = _cleanInlineCss(
        body,
        tagName: isOuterCanvas ? 'body' : 'div',
        adaptDarkTheme: adaptDarkTheme,
        parentBgLuminance: adaptDarkTheme ? 0.02 : 0.95,
      );
      if (cleanBody.isNotEmpty) {
        out.write('$header { $cleanBody } ');
      }
    }
    return out.toString().trim();
  }

  static double? _parsePxLength(String token) {
    final lower = token.trim().toLowerCase();
    if (lower == '0') return 0.0;
    if (lower.endsWith('px')) {
      return double.tryParse(lower.substring(0, lower.length - 2).trim());
    }
    if (lower.endsWith('pt')) {
      final pt = double.tryParse(lower.substring(0, lower.length - 2).trim());
      return pt != null ? pt * 1.333 : null;
    }
    return double.tryParse(lower);
  }

  static String? _clampSpacingValue(
    String val, {
    required double maxHorizontal,
    required double maxVertical,
    required bool allowHorizontal,
  }) {
    final parts = val
        .trim()
        .split(RegExp(r'\s+'))
        .where((p) => p.isNotEmpty && p.toLowerCase() != '!important')
        .toList();
    if (parts.isEmpty) return null;

    String clampToken(String tok, double maxVal) {
      if (tok.toLowerCase() == 'auto') {
        return allowHorizontal ? 'auto' : '0px';
      }
      final px = _parsePxLength(tok);
      if (px != null) {
        final clamped = px.clamp(0.0, maxVal);
        return '${clamped.toStringAsFixed(clamped == clamped.roundToDouble() ? 0 : 1)}px';
      }
      if (tok.startsWith('-')) return '0px';
      if (tok.endsWith('%')) return '0px';
      return tok;
    }

    if (parts.length == 1) {
      final v = clampToken(parts[0], maxVertical);
      final h = allowHorizontal ? clampToken(parts[0], maxHorizontal) : '0px';
      return v == h ? v : '$v $h';
    }
    if (parts.length == 2) {
      final v = clampToken(parts[0], maxVertical);
      final h = allowHorizontal ? clampToken(parts[1], maxHorizontal) : '0px';
      return '$v $h';
    }
    if (parts.length == 3) {
      final t = clampToken(parts[0], maxVertical);
      final h = allowHorizontal ? clampToken(parts[1], maxHorizontal) : '0px';
      final b = clampToken(parts[2], maxVertical);
      return '$t $h $b';
    }
    final t = clampToken(parts[0], maxVertical);
    final r = allowHorizontal ? clampToken(parts[1], maxHorizontal) : '0px';
    final b = clampToken(parts[2], maxVertical);
    final l = allowHorizontal ? clampToken(parts[3], maxHorizontal) : '0px';
    return '$t $r $b $l';
  }

  /// Cleans CSS declarations and adapts colors for dark mode when enabled.
  /// Returns `(cleanedCss, effectiveBgLuminance)`.
  static (String, double) _cleanInlineCss(
    String rawInline, {
    required String tagName,
    required bool adaptDarkTheme,
    required double parentBgLuminance,
    String? fallbackBgColor,
  }) {
    final withoutComments = rawInline.replaceAll(RegExp(r'/\*[\s\S]*?\*/'), '');
    if (withoutComments.contains('{') || withoutComments.contains('}')) {
      return ('', parentBgLuminance);
    }

    final declMap = <String, String>{};
    for (final part in withoutComments.split(';')) {
      final decl = part.trim();
      if (decl.isEmpty) continue;
      final colon = decl.indexOf(':');
      if (colon <= 0) continue;
      final prop = decl.substring(0, colon).trim().toLowerCase();
      var val = decl.substring(colon + 1).trim();
      val = val.replaceAll(RegExp(r'\s*!important\s*$', caseSensitive: false), '').trim();
      if (prop.isEmpty || val.isEmpty || prop.startsWith('--')) continue;

      final lowerVal = val.toLowerCase();
      if (prop.startsWith('mso-') ||
          _cssCalcPattern.hasMatch(lowerVal) ||
          _urlFunctionPattern.hasMatch(lowerVal)) {
        continue;
      }

      // Strip positioning, fixed dimensions, and overflow-causing properties.
      if (prop == 'position' ||
          prop == 'top' ||
          prop == 'left' ||
          prop == 'right' ||
          prop == 'bottom' ||
          prop == 'z-index' ||
          prop == 'float' ||
          prop == 'clear' ||
          prop == 'overflow' ||
          prop == 'overflow-x' ||
          prop == 'overflow-y' ||
          prop == 'transform' ||
          prop == 'transition' ||
          prop == 'animation' ||
          prop == 'background-image' ||
          prop == 'list-style-image' ||
          prop == 'min-width' ||
          prop == 'max-width' ||
          prop == 'min-height' ||
          prop == 'max-height') {
        continue;
      }

      if (prop == 'width' || prop == 'height') {
        if (tagName != 'img') {
          continue;
        }
        final px = _parsePxLength(val);
        if (px == null || px <= 0) continue;
        val = '${px.clamp(1.0, 1200.0).round()}px';
      }

      if (prop == 'white-space' && lowerVal == 'nowrap') {
        val = 'normal';
      }

      if (prop == 'margin-left' || prop == 'margin-right') {
        continue;
      }
      if (prop == 'margin') {
        final clamped = _clampSpacingValue(
          val,
          maxHorizontal: 0,
          maxVertical: 32,
          allowHorizontal: false,
        );
        if (clamped == null) continue;
        val = clamped;
      } else if (prop == 'margin-top' || prop == 'margin-bottom') {
        final px = _parsePxLength(val);
        if (px != null) {
          val = '${px.clamp(0.0, 32.0).round()}px';
        } else if (val.startsWith('-')) {
          continue;
        }
      } else if (prop == 'padding') {
        final clamped = _clampSpacingValue(
          val,
          maxHorizontal: 28,
          maxVertical: 36,
          allowHorizontal: true,
        );
        if (clamped == null) continue;
        val = clamped;
      } else if (prop == 'padding-left' || prop == 'padding-right') {
        final px = _parsePxLength(val);
        if (px != null) {
          val = '${px.clamp(0.0, 28.0).round()}px';
        } else if (val.startsWith('-')) {
          continue;
        }
      } else if (prop == 'padding-top' || prop == 'padding-bottom') {
        final px = _parsePxLength(val);
        if (px != null) {
          val = '${px.clamp(0.0, 36.0).round()}px';
        } else if (val.startsWith('-')) {
          continue;
        }
      }

      if (prop == 'background') {
        final extracted = _extractBackgroundColorFromShorthand(val);
        if (extracted != null) {
          declMap['background-color'] = extracted.toCssHexOrRgba();
        }
        continue;
      }

      if (prop == 'font-size') {
        final px = _parsePxLength(val);
        if (px != null && px <= 0) continue;
        if (px != null) {
          val = '${px.clamp(10.0, 34.0).round()}px';
        }
      }

      declMap[prop] = val;
    }

    if (fallbackBgColor != null &&
        fallbackBgColor.trim().isNotEmpty &&
        !declMap.containsKey('background-color')) {
      final parsedBg = _parseCssColor(fallbackBgColor);
      if (parsedBg != null) {
        declMap['background-color'] = parsedBg.toCssHexOrRgba();
      }
    }

    double effectiveBgLum = parentBgLuminance;
    final isOuterCanvas = tagName == 'body' || tagName == 'html';

    if (adaptDarkTheme) {
      final rawBg = declMap['background-color'];
      if (rawBg != null) {
        final parsedBg = _parseCssColor(rawBg);
        if (parsedBg != null) {
          final adapted = _adaptBackgroundForDarkMode(
            parsedBg,
            isOuterCanvas: isOuterCanvas,
          );
          if (adapted.a <= 0.01) {
            declMap.remove('background-color');
          } else {
            declMap['background-color'] = adapted.toCssHexOrRgba();
            effectiveBgLum = adapted.relativeLuminance;
          }
        }
      }

      final rawFg = declMap['color'];
      if (rawFg != null) {
        final parsedFg = _parseCssColor(rawFg);
        if (parsedFg != null) {
          final adaptedFg = _adaptForegroundForDarkMode(
            parsedFg,
            bgLuminance: effectiveBgLum,
          );
          declMap['color'] = adaptedFg.toCssHexOrRgba();
        }
      }

      for (final borderProp in const [
        'border-color',
        'border',
        'border-top',
        'border-bottom',
        'border-left',
        'border-right',
      ]) {
        final bVal = declMap[borderProp];
        if (bVal == null) continue;
        final parts = bVal.split(RegExp(r'\s+'));
        final updatedParts = parts.map((p) {
          final c = _parseCssColor(p);
          if (c == null) return p;
          return _adaptBorderForDarkMode(c).toCssHexOrRgba();
        }).toList();
        declMap[borderProp] = updatedParts.join(' ');
      }
    } else {
      final rawBg = declMap['background-color'];
      if (rawBg != null) {
        final parsedBg = _parseCssColor(rawBg);
        if (parsedBg != null && parsedBg.a > 0.2) {
          effectiveBgLum = parsedBg.relativeLuminance;
        }
      }
    }

    final result = declMap.entries.map((e) => '${e.key}: ${e.value}').join('; ');
    return (result, effectiveBgLum);
  }

  static bool _isAllowedHref(String rawHref) {
    final compact = rawHref
        .replaceAll(RegExp(r'[\x00-\x20]+'), '')
        .trim()
        .toLowerCase();
    if (compact.isEmpty) return false;
    if (compact.startsWith('#')) return true;
    return compact.startsWith('http://') ||
        compact.startsWith('https://') ||
        compact.startsWith('mailto:') ||
        compact.startsWith('tel:');
  }

  static bool _isSafeRasterDataUri(String src) {
    final lower = src.trim().toLowerCase();
    return lower.startsWith('data:image/png;base64,') ||
        lower.startsWith('data:image/jpeg;base64,') ||
        lower.startsWith('data:image/jpg;base64,') ||
        lower.startsWith('data:image/gif;base64,') ||
        lower.startsWith('data:image/webp;base64,') ||
        lower.startsWith('data:image/bmp;base64,') ||
        lower.startsWith('data:image/x-icon;base64,');
  }

  static bool _isTrackingPixelElement(dom.Element img) {
    final wAttr = (img.attributes['width'] ?? '').replaceAll('px', '').trim();
    final hAttr = (img.attributes['height'] ?? '').replaceAll('px', '').trim();
    final wVal = double.tryParse(wAttr);
    final hVal = double.tryParse(hAttr);
    if (wVal != null && hVal != null && wVal <= 1 && hVal <= 1) {
      return true;
    }

    final style = (img.attributes['style'] ?? '').toLowerCase();
    if (style.isNotEmpty) {
      if (RegExp(r'display\s*:\s*none').hasMatch(style) ||
          RegExp(r'visibility\s*:\s*hidden').hasMatch(style)) {
        return true;
      }
      final sw = RegExp(r'(?:^|;)\s*width\s*:\s*([0-9.]+)\s*px')
          .firstMatch(style);
      final sh = RegExp(r'(?:^|;)\s*height\s*:\s*([0-9.]+)\s*px')
          .firstMatch(style);
      if (sw != null && sh != null) {
        final swv = double.tryParse(sw.group(1)!) ?? 99;
        final shv = double.tryParse(sh.group(1)!) ?? 99;
        if (swv <= 1 && shv <= 1) return true;
      }
    }
    return false;
  }

  static String? _resolveCidSource(
    String rawCid,
    Map<String, String> inlineCids,
    List<EmailAttachment> attachments,
  ) {
    var cid = rawCid.trim();
    if (cid.startsWith('<') && cid.endsWith('>') && cid.length > 2) {
      cid = cid.substring(1, cid.length - 1).trim();
    }
    final cidLower = cid.toLowerCase();
    final cidPrefix = cidLower.split('@').first;

    String normalizeCidKey(String key) {
      var k = key.trim().toLowerCase();
      if (k.startsWith('<') && k.endsWith('>') && k.length > 2) {
        k = k.substring(1, k.length - 1).trim();
      }
      return k;
    }

    String? localPath = inlineCids[cid] ??
        inlineCids.entries
            .where((e) {
              final nk = normalizeCidKey(e.key);
              return nk == cidLower || nk.split('@').first == cidPrefix;
            })
            .map((e) => e.value)
            .firstOrNull;

    if (localPath == null || localPath.isEmpty) {
      localPath = attachments
          .where((a) {
            final lp = a.localPath;
            if (lp == null || lp.isEmpty) return false;
            final fn = a.fileName.toLowerCase();
            final acid = a.contentId != null
                ? normalizeCidKey(a.contentId!)
                : null;
            return fn == cidLower ||
                fn == cidPrefix ||
                fn == 'cid_$cidLower' ||
                acid == cidLower ||
                (acid != null && acid.split('@').first == cidPrefix);
          })
          .map((a) => a.localPath)
          .firstOrNull;
    }

    if (localPath != null && localPath.isNotEmpty) {
      final file = File(localPath);
      if (file.existsSync()) {
        try {
          final bytes = file.readAsBytesSync();
          if (bytes.isNotEmpty && bytes.length <= 4 * 1024 * 1024) {
            final mime = _guessImageMime(localPath, bytes);
            return 'data:$mime;base64,${base64Encode(bytes)}';
          }
          return Uri.file(localPath).toString();
        } catch (_) {}
      }
    }
    return null;
  }

  /// Flattens layout-only wrapper tables into `<div>` blocks while preserving
  /// genuine multi-column / header data tables.
  static void _normalizeTables(dom.Element root) {
    final tables = root.querySelectorAll('table').reversed.toList();
    for (final table in tables) {
      if (table.parent == null) continue;
      if (_shouldFlattenTable(table)) {
        _flattenTableIntoDivs(table);
      } else {
        // Strip legacy width/height/cellspacing/cellpadding from kept tables;
        // ReadingPaneView's table extension handles sizing and spacing cleanly.
        table.attributes.remove('width');
        table.attributes.remove('height');
        for (final cell in table.querySelectorAll('td, th')) {
          cell.attributes.remove('width');
          cell.attributes.remove('height');
        }
      }
    }
  }

  static int _tableNestingDepth(dom.Element table) {
    int depth = 0;
    dom.Node? cur = table.parent;
    while (cur != null) {
      if (cur is dom.Element && cur.localName == 'table') {
        depth++;
      }
      cur = cur.parent;
    }
    return depth;
  }

  static List<dom.Element> _directTableRows(dom.Element table) {
    final rows = <dom.Element>[];
    for (final child in table.children) {
      final tag = child.localName;
      if (tag == 'tr') {
        rows.add(child);
      } else if (tag == 'thead' || tag == 'tbody' || tag == 'tfoot') {
        for (final grand in child.children) {
          if (grand.localName == 'tr') rows.add(grand);
        }
      }
    }
    return rows;
  }

  static bool _shouldFlattenTable(dom.Element table) {
    final role = (table.attributes['role'] ?? '').trim().toLowerCase();
    if (role == 'presentation' || role == 'none') return true;
    if (_tableNestingDepth(table) >= 2) return true;

    final rows = _directTableRows(table);
    if (rows.isEmpty) return true;

    bool hasTh = false;
    int maxCols = 0;
    bool containsNestedTable = false;

    for (final row in rows) {
      final cells = row.children
          .where((c) => c.localName == 'td' || c.localName == 'th')
          .toList();
      if (cells.length > maxCols) maxCols = cells.length;
      for (final cell in cells) {
        if (cell.localName == 'th') hasTh = true;
        if (cell.querySelector('table') != null) containsNestedTable = true;
      }
    }

    if (containsNestedTable && !hasTh) return true;
    if (maxCols <= 1 && !hasTh) return true;
    return false;
  }

  static void _flattenTableIntoDivs(dom.Element table) {
    final replacement = dom.Element.tag('div');
    final tableStyle = table.attributes['style'];
    if (tableStyle != null && tableStyle.trim().isNotEmpty) {
      replacement.attributes['style'] = tableStyle;
    }
    final tableBg = table.attributes['bgcolor'];
    if (tableBg != null && tableBg.trim().isNotEmpty) {
      replacement.attributes['bgcolor'] = tableBg;
    }

    final rows = _directTableRows(table);
    for (final row in rows) {
      final rowDiv = dom.Element.tag('div');
      final rowStyle = row.attributes['style'];
      if (rowStyle != null && rowStyle.trim().isNotEmpty) {
        rowDiv.attributes['style'] = rowStyle;
      }
      final rowBg = row.attributes['bgcolor'];
      if (rowBg != null && rowBg.trim().isNotEmpty) {
        rowDiv.attributes['bgcolor'] = rowBg;
      }

      for (final cell in row.children) {
        if (cell.localName != 'td' && cell.localName != 'th') continue;
        final cellDiv = dom.Element.tag('div');
        final cellStyle = cell.attributes['style'];
        if (cellStyle != null && cellStyle.trim().isNotEmpty) {
          cellDiv.attributes['style'] = cellStyle;
        }
        final cellBg = cell.attributes['bgcolor'];
        if (cellBg != null && cellBg.trim().isNotEmpty) {
          cellDiv.attributes['bgcolor'] = cellBg;
        }
        final align = cell.attributes['align'];
        if (align != null && align.trim().isNotEmpty) {
          cellDiv.attributes['align'] = align;
        }
        while (cell.nodes.isNotEmpty) {
          cellDiv.append(cell.nodes.first.remove());
        }
        rowDiv.append(cellDiv);
      }

      if (rowDiv.nodes.isNotEmpty) {
        replacement.append(rowDiv);
      }
    }

    table.replaceWith(replacement);
  }

  /// Caps wrapper nesting depth on `<div>`/`<section>`/`<article>`/`<center>`
  /// so deeply nested marketing digests cannot overflow render stacks.
  static void _capWrapperDepth(dom.Element root, {int maxDepth = 10}) {
    void visit(dom.Element parent, int divDepth) {
      final children = List<dom.Node>.from(parent.nodes);
      for (final node in children) {
        if (node is! dom.Element) continue;
        final tag = node.localName ?? '';
        final isWrapper = tag == 'div' ||
            tag == 'section' ||
            tag == 'article' ||
            tag == 'center';
        if (isWrapper) {
          if (divDepth >= maxDepth) {
            visit(node, divDepth);
            final idx = parent.nodes.indexOf(node);
            if (idx != -1) {
              final promoted = List<dom.Node>.from(node.nodes);
              node.remove();
              for (int k = 0; k < promoted.length; k++) {
                parent.nodes.insert(idx + k, promoted[k]);
              }
            }
          } else {
            visit(node, divDepth + 1);
          }
        } else {
          visit(node, divDepth);
        }
      }
    }

    visit(root, 0);
  }

  static void _removeCommentsAndBlockedElements(dom.Element root) {
    final nodes = List<dom.Node>.from(root.nodes);
    for (final node in nodes) {
      if (node is dom.Comment) {
        node.remove();
        continue;
      }
      if (node is dom.Element) {
        final tag = (node.localName ?? '').toLowerCase();
        if (_blockedElements.contains(tag)) {
          node.remove();
          continue;
        }
        if (tag == 'button') {
          final span = dom.Element.tag('span');
          for (final entry in node.attributes.entries) {
            span.attributes[entry.key.toString()] = entry.value;
          }
          while (node.nodes.isNotEmpty) {
            span.append(node.nodes.first.remove());
          }
          node.replaceWith(span);
          _removeCommentsAndBlockedElements(span);
          continue;
        }
        _removeCommentsAndBlockedElements(node);
      }
    }
  }

  static String sanitize(
    String rawHtml, {
    required bool blockRemoteImages,
    bool blockTracking = true,
    Map<String, String> inlineCids = const {},
    List<EmailAttachment> attachments = const [],
    bool adaptDarkTheme = false,
  }) {
    return sanitizeDetailed(
      rawHtml,
      blockRemoteImages: blockRemoteImages,
      blockTracking: blockTracking,
      inlineCids: inlineCids,
      attachments: attachments,
      adaptDarkTheme: adaptDarkTheme,
    ).html;
  }

  static SanitizedHtmlResult sanitizeDetailed(
    String rawHtml, {
    required bool blockRemoteImages,
    bool blockTracking = true,
    Map<String, String> inlineCids = const {},
    List<EmailAttachment> attachments = const [],
    bool adaptDarkTheme = false,
  }) {
    var input = rawHtml;
    if (input.length > 450000) {
      input = input.substring(0, 450000);
    }

    final doc = html_parser.parse(input);
    final preservedStyles = <dom.Element>[];

    // Preserve sanitized <style> blocks from <head> before stripping <head>.
    final head = doc.head;
    if (head != null) {
      for (final styleEl in head.querySelectorAll('style')) {
        final cleanedCss = _cleanCssStylesheet(
          styleEl.text,
          adaptDarkTheme: adaptDarkTheme,
        );
        if (cleanedCss.isNotEmpty) {
          final safeStyle = dom.Element.tag('style')..text = cleanedCss;
          preservedStyles.add(safeStyle);
        }
      }
      head.remove();
    }

    final body = doc.body ?? doc.documentElement;
    if (body == null) {
      return const SanitizedHtmlResult(html: '');
    }

    _removeCommentsAndBlockedElements(body);

    // Sanitize any inline <style> tags inside <body>.
    for (final styleEl in body.querySelectorAll('style')) {
      final cleanedCss = _cleanCssStylesheet(
        styleEl.text,
        adaptDarkTheme: adaptDarkTheme,
      );
      if (cleanedCss.isEmpty) {
        styleEl.remove();
      } else {
        styleEl.text = cleanedCss;
      }
    }

    _normalizeTables(body);
    _capWrapperDepth(body, maxDepth: 10);

    int trackers = 0;
    int blockedRemote = 0;
    final suspiciousLinks = <String>[];

    void walkAndSanitize(dom.Element el, double parentBgLuminance) {
      final tag = (el.localName ?? '').toLowerCase();

      // Remove event handlers and unsafe attributes.
      final attrKeys = el.attributes.keys.map((k) => k.toString()).toList();
      for (final key in attrKeys) {
        final lk = key.toLowerCase();
        if (lk.startsWith('on') ||
            lk == 'srcdoc' ||
            lk == 'srcset' ||
            lk == 'poster' ||
            lk == 'ping' ||
            lk == 'formaction' ||
            lk == 'background' ||
            lk == 'xlink:href') {
          el.attributes.remove(key);
        }
      }

      if (tag != 'img') {
        el.attributes.remove('width');
        el.attributes.remove('height');
      }

      // Convert bgcolor attribute into normalized CSS background-color.
      final bgColorAttr = el.attributes.remove('bgcolor');

      // Sanitize <font color="..."> in dark mode.
      if (tag == 'font' && adaptDarkTheme) {
        final fontColor = el.attributes['color'];
        if (fontColor != null) {
          final parsed = _parseCssColor(fontColor);
          if (parsed != null) {
            el.attributes['color'] = _adaptForegroundForDarkMode(
              parsed,
              bgLuminance: parentBgLuminance,
            ).toCssHexOrRgba();
          }
        }
      }

      // Map legacy align attribute on blocks if text-align isn't already set.
      final alignAttr = el.attributes['align']?.trim().toLowerCase();
      String? extraAlignCss;
      if (alignAttr == 'center' || alignAttr == 'right' || alignAttr == 'left') {
        if (tag == 'p' ||
            tag == 'div' ||
            tag == 'td' ||
            tag == 'th' ||
            tag == 'h1' ||
            tag == 'h2' ||
            tag == 'h3' ||
            tag == 'h4') {
          extraAlignCss = 'text-align: $alignAttr';
        }
      }

      // Sanitize inline CSS + dark-mode color adaptation.
      final rawStyle = el.attributes['style'] ?? '';
      final combinedStyle = extraAlignCss != null &&
              !rawStyle.toLowerCase().contains('text-align')
          ? (rawStyle.isEmpty ? extraAlignCss : '$extraAlignCss; $rawStyle')
          : rawStyle;

      final (cleanedStyle, currentBgLuminance) = _cleanInlineCss(
        combinedStyle,
        tagName: tag,
        adaptDarkTheme: adaptDarkTheme,
        parentBgLuminance: parentBgLuminance,
        fallbackBgColor: bgColorAttr,
      );
      if (cleanedStyle.isEmpty) {
        el.attributes.remove('style');
      } else {
        el.attributes['style'] = cleanedStyle;
      }

      // Sanitize <a href="...">
      if (tag == 'a') {
        final href = (el.attributes['href'] ?? '').trim();
        if (href.isNotEmpty) {
          if (!_isAllowedHref(href)) {
            el.attributes['href'] = '#';
          } else {
            final lower = href.toLowerCase();
            if (lower.contains('xn--') ||
                RegExp(r'^https?://\d{1,3}(\.\d{1,3}){3}').hasMatch(lower)) {
              suspiciousLinks.add(href);
            }
          }
        }
      }

      // Sanitize <img ...>
      if (tag == 'img') {
        if (blockTracking && _isTrackingPixelElement(el)) {
          trackers++;
          el.remove();
          return;
        }

        final rawSrc = (el.attributes['src'] ?? '').trim();
        final compactSrc =
            rawSrc.replaceAll(RegExp(r'[\x00-\x20]+'), '').toLowerCase();

        if (compactSrc.startsWith('cid:')) {
          final cid = rawSrc.substring(4);
          final resolved = _resolveCidSource(cid, inlineCids, attachments);
          if (resolved != null) {
            el.attributes['src'] = resolved;
          }
        } else if (compactSrc.startsWith('data:')) {
          if (!_isSafeRasterDataUri(rawSrc)) {
            el.attributes.remove('src');
          }
        } else if (compactSrc.startsWith('http://') ||
            compactSrc.startsWith('https://') ||
            compactSrc.startsWith('//')) {
          final normalized = normalizeRemoteUrl(rawSrc);
          if (blockRemoteImages) {
            blockedRemote++;
            el.attributes.remove('src');
            el.attributes['alt'] = '[Remote image blocked]';
            el.attributes['data-blocked-src'] = normalized;
          } else {
            el.attributes['src'] = normalized;
          }
        } else if (rawSrc.isNotEmpty) {
          // Block file://, asset:, javascript:, vbscript:, blob:, etc.
          el.attributes.remove('src');
        }
      }

      final children = List<dom.Element>.from(el.children);
      for (final child in children) {
        walkAndSanitize(child, currentBgLuminance);
      }
    }

    walkAndSanitize(body, adaptDarkTheme ? 0.02 : 0.95);

    // Prepend sanitized <style> blocks from <head>.
    for (int idx = preservedStyles.length - 1; idx >= 0; idx--) {
      body.nodes.insert(0, preservedStyles[idx]);
    }

    var outputHtml = body.innerHtml;
    // Keep URL query separators readable inside src/data-blocked-src attributes
    // for downstream regex-based image hydration and tests.
    outputHtml = outputHtml.replaceAllMapped(
      RegExp(
        r'''\b(src|data-blocked-src)=("([^"]*)"|'([^']*)')''',
        caseSensitive: false,
      ),
      (m) {
        final attr = m.group(1)!;
        final doubleQuoted = m.group(3);
        final singleQuoted = m.group(4);
        final quote = doubleQuoted != null ? '"' : "'";
        final val = (doubleQuoted ?? singleQuoted ?? '')
            .replaceAll('&amp;', '&');
        return '$attr=$quote$val$quote';
      },
    );

    return SanitizedHtmlResult(
      html: outputHtml,
      trackingPixelsBlocked: trackers,
      remoteImagesBlocked: blockedRemote,
      suspiciousLinks: suspiciousLinks,
    );
  }

  static String _guessImageMime(String path, List<int> bytes) {
    if (bytes.length >= 3 &&
        bytes[0] == 0xFF &&
        bytes[1] == 0xD8 &&
        bytes[2] == 0xFF) {
      return 'image/jpeg';
    }
    if (bytes.length >= 8 &&
        bytes[0] == 0x89 &&
        bytes[1] == 0x50 &&
        bytes[2] == 0x4E &&
        bytes[3] == 0x47) {
      return 'image/png';
    }
    if (bytes.length >= 6 && bytes[0] == 0x47 && bytes[1] == 0x49) {
      return 'image/gif';
    }
    if (bytes.length >= 12 && bytes[0] == 0x52 && bytes[8] == 0x57) {
      return 'image/webp';
    }
    final lower = path.toLowerCase();
    if (lower.endsWith('.png')) return 'image/png';
    if (lower.endsWith('.gif')) return 'image/gif';
    if (lower.endsWith('.webp')) return 'image/webp';
    return 'image/jpeg';
  }
}
