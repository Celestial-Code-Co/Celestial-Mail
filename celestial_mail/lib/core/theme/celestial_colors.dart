import 'package:flutter/material.dart';

/// Wallpaper themes for CELESTIAL Mail.
enum CelestialWallpaper {
  none,
  aurora,
  ocean,
  forest,
  nebula,
  midnight,
  custom,
}

/// How a custom or preset wallpaper image is positioned.
enum WallpaperPosition { fill, fit, stretch, center, tile }

/// Exact color tokens extracted and sampled directly from the CELESTIAL Mail
/// 96-page design specification PDF.
class CelestialColors {
  // --- Wallpapers / Subtle Ambient Vignettes ---
  static const List<Color> auroraGradient = [
    Color(0xFF081220),
    Color(0xFF0D172A),
    Color(0xFF12142B),
  ];

  static const List<Color> oceanGradient = [
    Color(0xFF071524),
    Color(0xFF0B1C30),
    Color(0xFF0A1828),
  ];

  static const List<Color> forestGradient = [
    Color(0xFF061715),
    Color(0xFF0B211E),
    Color(0xFF07191C),
  ];

  // --- Dark Theme Colors (Exact PDF Page 2 Sampling) ---
  static const Color darkPage = Color(0xFF000000);
  static const Color darkSurface = Color(0xFF000000);
  static const Color darkContent = Color(0xFF000000);
  static const Color darkSoft = Color(0xFF080808);
  static const Color darkLine = Color(0xFF202020);
  static const Color darkBorder = Color(0xFF202020);
  static const Color darkText = Color(0xFFFFFFFF);
  static const Color darkTextSecondary = Color(0xFFA1A1AA);
  static const Color darkMuted = Color(0xFF666666);
  static const Color darkAccent = Color(0xFFA8B8FF); // Periwinkle pill button
  static const Color darkAccentHover = Color(0xFFBCC9FF);
  static const Color darkActionText = Color(0xFF000000);
  static const Color darkTopEdge = Color(0x18202020);
  static const Color darkGlassTint = Color(0xFF080808);
  static const Color darkGlassContent = Color(0xFF080808);
  static const Color darkSearch = Color(0xFF080808);
  static const Color darkSearchBorder = Color(0xFF202020);
  static const Color darkSelectedNav = Color(0xFF101010);
  static const Color darkSelectedCard = Color(0xFF080808);
  static const Color darkHover = Color(0xFF101010);
  static const Color darkBanner = Color(0xFF080808);
  static const Color darkBannerBorder = Color(0xFF202020);
  static const Color darkAttachment = Color(0xFF080808);
  static const Color darkAttachmentBorder = Color(0xFF202020);
  static const Color darkDanger = Color(0xFFEF4444);
  static const Color darkStatusOnline = Color(0xFF22C55E); // Green online dot
  static const Color darkStatusUnread = Color(
    0xFF38BDF8,
  ); // Bright cyan-blue unread dot

  // --- Light Theme Colors (Exact PDF Page 3 Sampling) ---
  static const Color lightPage = Color(0xFFF4F6FB); // Clean soft light canvas
  static const Color lightSurface = Color(0xFFE9EDF6); // Sidebar surface
  static const Color lightContent = Color(
    0xFFFFFFFF,
  ); // Reading pane & white cards
  static const Color lightSoft = Color(0xFFF2F4FB);
  static const Color lightLine = Color(0xFFDDE3F0);
  static const Color lightBorder = Color(0xFFDDE3F0);
  static const Color lightText = Color(0xFF0F172A); // Slate 900
  static const Color lightTextSecondary = Color(0xFF475569); // Slate 600
  static const Color lightMuted = Color(0xFF8B98AD); // Slate 400
  static const Color lightAccent = Color(0xFF3F57A8); // Deep royal blue button
  static const Color lightAccentHover = Color(0xFF32478D);
  static const Color lightActionText = Color(0xFFFFFFFF);
  static const Color lightTopEdge = Color(0xA6FFFFFF);
  static const Color lightGlassTint = Color(0xFFE9EDF6);
  static const Color lightGlassContent = Color(0xFFFFFFFF);
  static const Color lightSearch = Color(0xFFFFFFFF);
  static const Color lightSearchBorder = Color(0xFFD4DCED);
  static const Color lightSelectedNav = Color(0xFFDAE2FF); // Light periwinkle
  static const Color lightSelectedCard = Color(0xFFDFE6F9);
  static const Color lightHover = Color(0xFFF0F4FC);
  static const Color lightBanner = Color(0xFFE6F2F4);
  static const Color lightBannerBorder = Color(0xFFBFDDE3);
  static const Color lightAttachment = Color(0xFFF2F4FB);
  static const Color lightAttachmentBorder = Color(0xFFDDE3F2);
  static const Color lightDanger = Color(0xFFDC2626);
  static const Color lightStatusOnline = Color(0xFF16A34A);
  static const Color lightStatusUnread = Color(0xFF2563EB);

  // --- Tag Palette ---
  static const Color tagWork = Color(0xFF3B82F6); // Blue
  static const Color tagDesign = Color(0xFF14B8A6); // Teal
  static const Color tagPersonal = Color(0xFFA855F7); // Purple
  static const Color tagImportant = Color(0xFFF59E0B); // Amber

  static const List<Color> tagColors = [
    Color(0xFF3B82F6),
    Color(0xFF14B8A6),
    Color(0xFFA855F7),
    Color(0xFFF59E0B),
    Color(0xFFEF4444),
    Color(0xFF10B981),
  ];
}

/// Dynamic theme palette for the active brightness mode.
class CelestialThemePalette {
  final bool isDark;
  final bool isAmoled;
  final Color page;
  final Color surface;
  final Color content;
  final Color soft;
  final Color line;
  final Color border;
  final Color text;
  final Color textSecondary;
  final Color muted;
  final Color accent;
  final Color accentHover;
  final Color actionText;
  final Color topEdge;
  final Color glassTint;
  final Color glassContent;
  final Color search;
  final Color searchBorder;
  final Color selectedNav;
  final Color selectedCard;
  final Color hover;
  final Color banner;
  final Color bannerBorder;
  final Color attachment;
  final Color attachmentBorder;
  final Color danger;
  final Color statusOnline;
  final Color statusUnread;

  const CelestialThemePalette({
    required this.isDark,
    required this.isAmoled,
    required this.page,
    required this.surface,
    required this.content,
    required this.soft,
    required this.line,
    required this.border,
    required this.text,
    required this.textSecondary,
    required this.muted,
    required this.accent,
    required this.accentHover,
    required this.actionText,
    required this.topEdge,
    required this.glassTint,
    required this.glassContent,
    required this.search,
    required this.searchBorder,
    required this.selectedNav,
    required this.selectedCard,
    required this.hover,
    required this.banner,
    required this.bannerBorder,
    required this.attachment,
    required this.attachmentBorder,
    required this.danger,
    required this.statusOnline,
    required this.statusUnread,
  });

  factory CelestialThemePalette.of(BuildContext context) {
    final theme = Theme.of(context);
    if (theme.extension<CelestialThemeVariant>()?.isAmoled == true) {
      return amoled;
    }
    return theme.brightness == Brightness.dark ? dark : light;
  }

  static const CelestialThemePalette light = CelestialThemePalette(
    isDark: false,
    isAmoled: false,
    page: CelestialColors.lightPage,
    surface: CelestialColors.lightSurface,
    content: CelestialColors.lightContent,
    soft: CelestialColors.lightSoft,
    line: CelestialColors.lightLine,
    border: CelestialColors.lightBorder,
    text: CelestialColors.lightText,
    textSecondary: CelestialColors.lightTextSecondary,
    muted: CelestialColors.lightMuted,
    accent: CelestialColors.lightAccent,
    accentHover: CelestialColors.lightAccentHover,
    actionText: CelestialColors.lightActionText,
    topEdge: CelestialColors.lightTopEdge,
    glassTint: CelestialColors.lightGlassTint,
    glassContent: CelestialColors.lightGlassContent,
    search: CelestialColors.lightSearch,
    searchBorder: CelestialColors.lightSearchBorder,
    selectedNav: CelestialColors.lightSelectedNav,
    selectedCard: CelestialColors.lightSelectedCard,
    hover: CelestialColors.lightHover,
    banner: CelestialColors.lightBanner,
    bannerBorder: CelestialColors.lightBannerBorder,
    attachment: CelestialColors.lightAttachment,
    attachmentBorder: CelestialColors.lightAttachmentBorder,
    danger: CelestialColors.lightDanger,
    statusOnline: CelestialColors.lightStatusOnline,
    statusUnread: CelestialColors.lightStatusUnread,
  );

  static const CelestialThemePalette dark = CelestialThemePalette(
    isDark: true,
    isAmoled: false,
    page: CelestialColors.darkPage,
    surface: CelestialColors.darkSurface,
    content: CelestialColors.darkContent,
    soft: CelestialColors.darkSoft,
    line: CelestialColors.darkLine,
    border: CelestialColors.darkBorder,
    text: CelestialColors.darkText,
    textSecondary: CelestialColors.darkTextSecondary,
    muted: CelestialColors.darkMuted,
    accent: CelestialColors.darkAccent,
    accentHover: CelestialColors.darkAccentHover,
    actionText: CelestialColors.darkActionText,
    topEdge: CelestialColors.darkTopEdge,
    glassTint: CelestialColors.darkGlassTint,
    glassContent: CelestialColors.darkGlassContent,
    search: CelestialColors.darkSearch,
    searchBorder: CelestialColors.darkSearchBorder,
    selectedNav: CelestialColors.darkSelectedNav,
    selectedCard: CelestialColors.darkSelectedCard,
    hover: CelestialColors.darkHover,
    banner: CelestialColors.darkBanner,
    bannerBorder: CelestialColors.darkBannerBorder,
    attachment: CelestialColors.darkAttachment,
    attachmentBorder: CelestialColors.darkAttachmentBorder,
    danger: CelestialColors.darkDanger,
    statusOnline: CelestialColors.darkStatusOnline,
    statusUnread: CelestialColors.darkStatusUnread,
  );

  static const CelestialThemePalette amoled = CelestialThemePalette(
    isDark: true,
    isAmoled: true,
    page: Color(0xFF000000),
    surface: Color(0xFF000000),
    content: Color(0xFF000000),
    soft: Color(0xFF080808),
    line: Color(0xFF202020),
    border: Color(0xFF202020),
    text: Color(0xFFFFFFFF),
    textSecondary: Color(0xFFA1A1AA),
    muted: Color(0xFF666666),
    accent: CelestialColors.darkAccent,
    accentHover: CelestialColors.darkAccentHover,
    actionText: Color(0xFF000000),
    topEdge: Color(0x18202020),
    glassTint: Color(0xFF080808),
    glassContent: Color(0xFF080808),
    search: Color(0xFF080808),
    searchBorder: Color(0xFF202020),
    selectedNav: Color(0xFF101010),
    selectedCard: Color(0xFF101010),
    hover: Color(0xFF101010),
    banner: Color(0xFF080808),
    bannerBorder: Color(0xFF202020),
    attachment: Color(0xFF080808),
    attachmentBorder: Color(0xFF202020),
    danger: CelestialColors.darkDanger,
    statusOnline: CelestialColors.darkStatusOnline,
    statusUnread: CelestialColors.darkStatusUnread,
  );
}

class CelestialThemeVariant extends ThemeExtension<CelestialThemeVariant> {
  final bool isAmoled;

  const CelestialThemeVariant({required this.isAmoled});

  @override
  CelestialThemeVariant copyWith({bool? isAmoled}) =>
      CelestialThemeVariant(isAmoled: isAmoled ?? this.isAmoled);

  @override
  CelestialThemeVariant lerp(
    ThemeExtension<CelestialThemeVariant>? other,
    double t,
  ) {
    if (other is! CelestialThemeVariant) return this;
    return t < 0.5 ? this : other;
  }
}
