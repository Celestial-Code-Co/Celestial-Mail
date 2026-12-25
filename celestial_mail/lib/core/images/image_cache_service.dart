import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:http/http.dart' as http;

import '../html/html_sanitizer.dart';
import '../rust/native_mail_service.dart';

class CachedImageResult {
  final String url;
  final String? localPath;
  final String? mimeType;
  final String? dataUri;
  final bool isValid;
  final String? error;

  const CachedImageResult({
    required this.url,
    this.localPath,
    this.mimeType,
    this.dataUri,
    required this.isValid,
    this.error,
  });
}

class HydratedHtmlImagesResult {
  final String html;
  final int totalRemoteImages;
  final int loadedCount;
  final List<String> failedUrls;

  const HydratedHtmlImagesResult({
    required this.html,
    this.totalRemoteImages = 0,
    this.loadedCount = 0,
    this.failedUrls = const [],
  });
}

/// Validates, persists atomically to disk, deduplicates, caches, and decodes
/// remote and inline images before marking them complete.
class ImageCacheService {
  ImageCacheService._();
  static final ImageCacheService instance = ImageCacheService._();

  final Map<String, Future<CachedImageResult>> _inFlight = {};
  final Map<String, CachedImageResult> _memoryCache = {};

  static final RegExp _remoteImgTag = RegExp(
    r'''(<img\b[^>]*?)\ssrc\s*=\s*(?:(['"])\s*((?:https?:)?\/\/[^'"]*?)\s*\2|((?:https?:)?\/\/[^\s>]+))''',
    caseSensitive: false,
  );

  Directory _cacheDirectory() {
    final root = NativeMailService.instance.storageRoot;
    final base = (root != null && root.isNotEmpty)
        ? root
        : Directory.systemTemp.path;
    return Directory('$base${Platform.pathSeparator}ImageCache');
  }

  bool isPathInCache(String filePath) {
    try {
      final cachePath = _cacheDirectory().absolute.path.toLowerCase();
      final targetPath = File(filePath).absolute.path.toLowerCase();
      return targetPath.startsWith('$cachePath${Platform.pathSeparator}') ||
          targetPath.startsWith('$cachePath/');
    } catch (_) {
      return false;
    }
  }

  String _cacheKey(String url) {
    // 64-bit FNV-1a + length hex for collision-resistant deterministic cache filename
    var h1 = 0xcbf29ce484222325;
    var h2 = 0x9e3779b97f4a7c15;
    for (final b in utf8.encode(url)) {
      h1 ^= b;
      h1 = (h1 * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF;
      h2 ^= (b + 0x9d);
      h2 = (h2 * 0x85ebca6b) & 0xFFFFFFFFFFFFFFFF;
    }
    return '${h1.toRadixString(16).padLeft(16, '0')}${h2.toRadixString(16).padLeft(16, '0')}_${url.length}';
  }

  static String? detectImageMime(Uint8List bytes) {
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
        bytes[3] == 0x47 &&
        bytes[4] == 0x0D &&
        bytes[5] == 0x0A &&
        bytes[6] == 0x1A &&
        bytes[7] == 0x0A) {
      return 'image/png';
    }
    if (bytes.length >= 6 &&
        bytes[0] == 0x47 &&
        bytes[1] == 0x49 &&
        bytes[2] == 0x46 &&
        bytes[3] == 0x38 &&
        (bytes[4] == 0x37 || bytes[4] == 0x39) &&
        bytes[5] == 0x61) {
      return 'image/gif';
    }
    if (bytes.length >= 12 &&
        bytes[0] == 0x52 &&
        bytes[1] == 0x49 &&
        bytes[2] == 0x46 &&
        bytes[3] == 0x46 &&
        bytes[8] == 0x57 &&
        bytes[9] == 0x45 &&
        bytes[10] == 0x42 &&
        bytes[11] == 0x50) {
      return 'image/webp';
    }
    if (bytes.length >= 2 && bytes[0] == 0x42 && bytes[1] == 0x4D) {
      return 'image/bmp';
    }
    if (bytes.length >= 4 &&
        bytes[0] == 0x00 &&
        bytes[1] == 0x00 &&
        bytes[2] == 0x01 &&
        bytes[3] == 0x00) {
      return 'image/x-icon';
    }
    return null;
  }

  static String _extForMime(String mime) {
    switch (mime) {
      case 'image/jpeg':
        return 'jpg';
      case 'image/png':
        return 'png';
      case 'image/gif':
        return 'gif';
      case 'image/webp':
        return 'webp';
      case 'image/bmp':
        return 'bmp';
      case 'image/x-icon':
        return 'ico';
      default:
        return 'img';
    }
  }

  Future<bool> _verifyImageDecodable(Uint8List bytes) async {
    try {
      final codec = await ui.instantiateImageCodec(bytes);
      final frame = await codec.getNextFrame();
      final ok = frame.image.width > 0 && frame.image.height > 0;
      frame.image.dispose();
      codec.dispose();
      return ok;
    } catch (_) {
      return false;
    }
  }

  CachedImageResult? getCachedImageSync(String url) {
    final normalized = HtmlSanitizer.normalizeRemoteUrl(url);
    final mem = _memoryCache[normalized] ?? _memoryCache[url];
    if (mem != null &&
        mem.isValid &&
        mem.localPath != null &&
        File(mem.localPath!).existsSync()) {
      return mem;
    }
    final dir = _cacheDirectory();
    if (!dir.existsSync()) return null;
    final key = _cacheKey(normalized);
    for (final ext in const ['jpg', 'png', 'gif', 'webp', 'bmp', 'ico']) {
      final cached = File('${dir.path}${Platform.pathSeparator}$key.$ext');
      if (cached.existsSync()) {
        final mime = 'image/${ext == 'jpg' ? 'jpeg' : ext == 'ico' ? 'x-icon' : ext}';
        final res = CachedImageResult(
          url: normalized,
          localPath: cached.path,
          mimeType: mime,
          isValid: true,
        );
        _memoryCache[normalized] = res;
        return res;
      }
    }
    return null;
  }

  Future<CachedImageResult> resolveRemoteImage(
    String url, {
    bool forceRetry = false,
  }) {
    if (!forceRetry) {
      final mem = _memoryCache[url];
      if (mem != null &&
          mem.isValid &&
          mem.localPath != null &&
          File(mem.localPath!).existsSync()) {
        return Future.value(mem);
      }
    } else {
      _memoryCache.remove(url);
    }

    // Prevent duplicate concurrent downloads for the same URL
    final existing = _inFlight[url];
    if (existing != null) return existing;

    final future = _downloadValidateAndPersist(url, forceRetry: forceRetry)
        .whenComplete(() => _inFlight.remove(url));
    _inFlight[url] = future;
    return future;
  }

  Future<CachedImageResult> _downloadValidateAndPersist(
    String url, {
    required bool forceRetry,
  }) async {
    try {
      final dir = _cacheDirectory();
      await dir.create(recursive: true);
      final key = _cacheKey(url);

      // Check persisted cache first (with missing-file & corruption checks)
      if (!forceRetry) {
        for (final ext in const ['jpg', 'png', 'gif', 'webp', 'bmp', 'ico']) {
          final cached = File('${dir.path}${Platform.pathSeparator}$key.$ext');
          if (await cached.exists()) {
            final bytes = await cached.readAsBytes();
            final mime = detectImageMime(bytes);
            if (mime != null && await _verifyImageDecodable(bytes)) {
              final res = CachedImageResult(
                url: url,
                localPath: cached.path,
                mimeType: mime,
                isValid: true,
              );
              _memoryCache[url] = res;
              return res;
            }
            // Corrupt cache entry: invalidate and re-download
            try {
              await cached.delete();
            } catch (_) {}
          }
        }
      }

      // Download image with timeout and validate before persisting
      final uri = Uri.tryParse(url);
      if (uri == null || !(uri.isScheme('http') || uri.isScheme('https'))) {
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'Unsupported image URL scheme',
        );
      }

      final resp = await http
          .get(
            uri,
            headers: const {
              'User-Agent':
                  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) CelestialMail/1.0',
              // Do not advertise image/avif: many CDNs serve AVIF when listed,
              // which is unsupported by our decoder check and causes failures.
              'Accept': 'image/png,image/jpeg,image/gif,image/webp,image/bmp,*/*;q=0.8',
            },
          )
          .timeout(const Duration(seconds: 8));
      if (resp.statusCode < 200 || resp.statusCode >= 300) {
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'HTTP ${resp.statusCode}',
        );
      }

      final bytes = resp.bodyBytes;
      if (bytes.isEmpty) {
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'Empty image response',
        );
      }

      final mime = detectImageMime(bytes);
      if (mime == null) {
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'Unsupported or invalid image header',
        );
      }

      if (!await _verifyImageDecodable(bytes)) {
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'Image failed decode validation',
        );
      }

      // Atomic write via sibling .tmp file
      final ext = _extForMime(mime);
      final target = File('${dir.path}${Platform.pathSeparator}$key.$ext');
      final tmp = File(
        '${dir.path}${Platform.pathSeparator}.$key.tmp-${DateTime.now().microsecondsSinceEpoch}',
      );
      try {
        await tmp.writeAsBytes(bytes, flush: true);
        if (await target.exists()) {
          await target.delete();
        }
        await tmp.rename(target.path);
      } catch (e) {
        if (await tmp.exists()) {
          try {
            await tmp.delete();
          } catch (_) {}
        }
        return CachedImageResult(
          url: url,
          isValid: false,
          error: 'Failed to persist cached image: $e',
        );
      }

      final res = CachedImageResult(
        url: url,
        localPath: target.path,
        mimeType: mime,
        isValid: true,
      );
      _memoryCache[url] = res;
      return res;
    } catch (e) {
      return CachedImageResult(
        url: url,
        isValid: false,
        error: e.toString(),
      );
    }
  }

  Future<HydratedHtmlImagesResult> hydrateHtmlRemoteImages(
    String html, {
    bool forceRetry = false,
  }) async {
    final urls = <String>{};
    for (final m in _remoteImgTag.allMatches(html)) {
      final raw = m.group(3) ?? m.group(4) ?? '';
      final url = HtmlSanitizer.normalizeRemoteUrl(raw);
      if (url.isNotEmpty) urls.add(url);
    }
    if (urls.isEmpty) {
      return HydratedHtmlImagesResult(html: html);
    }

    final results = <String, CachedImageResult>{};
    final urlList = urls.toList();
    // Bounded concurrency of 8 downloads so slow CDN assets do not stall batches
    for (int i = 0; i < urlList.length; i += 8) {
      final chunk = urlList.sublist(i, (i + 8).clamp(0, urlList.length));
      final chunkResults = await Future.wait(
        chunk.map((u) => resolveRemoteImage(u, forceRetry: forceRetry)),
      );
      for (int j = 0; j < chunk.length; j++) {
        results[chunk[j]] = chunkResults[j];
      }
    }

    int loaded = 0;
    final failed = <String>[];
    final updatedHtml = html.replaceAllMapped(_remoteImgTag, (m) {
      final prefix = m.group(1) ?? '<img';
      final quote = m.group(2) ?? '"';
      final raw = m.group(3) ?? m.group(4) ?? '';
      final url = HtmlSanitizer.normalizeRemoteUrl(raw);
      final res = results[url];
      if (res != null && res.isValid) {
        final resolvedSrc = res.localPath != null
            ? Uri.file(res.localPath!).toString()
            : res.dataUri;
        if (resolvedSrc != null) {
          loaded++;
          return '$prefix src=$quote$resolvedSrc$quote';
        }
      }
      failed.add(url);
      return '$prefix alt="[Image failed to load]" data-failed-src=$quote$url$quote';
    });

    return HydratedHtmlImagesResult(
      html: updatedHtml,
      totalRemoteImages: urls.length,
      loadedCount: loaded,
      failedUrls: failed,
    );
  }

  Future<void> clearCache() async {
    _memoryCache.clear();
    final dir = _cacheDirectory();
    if (await dir.exists()) {
      await dir.delete(recursive: true);
    }
  }
}
