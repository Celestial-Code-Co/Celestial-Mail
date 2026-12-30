import 'package:material_ui/material_ui.dart';

/// Explicit theme modes supported by CELESTIAL Mail.
enum CelestialThemeMode { light, dark, amoled, system }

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

  // --- Dark Theme Colors (Apple-inspired Neutral Graphite) ---
  static const Color darkPage = Color(0xFF121316);
  static const Color darkSurface = Color(0xFF18191D);
  static const Color darkContent = Color(0xFF1D1E24);
  static const Color darkSoft = Color(0xFF252730);
  static const Color darkLine = Color(0xFF2E303A);
  static const Color darkBorder = Color(0xFF2E303A);
  static const Color darkText = Color(0xFFF3F4F6);
  static const Color darkTextSecondary = Color(0xFFB4B9C4);
  static const Color darkMuted = Color(0xFF858B99);
  static const Color darkAccent = Color(0xFF0A84FF); // Restrained System Blue
  static const Color darkAccentHover = Color(0xFF409CFF);
  static const Color darkActionText = Color(0xFFFFFFFF);
  static const Color darkTopEdge = Color(0x14FFFFFF);
  static const Color darkGlassTint = Color(0xF018191D);
  static const Color darkGlassContent = Color(0xF51D1E24);
  static const Color darkSearch = Color(0xFF22242C);
  static const Color darkSearchBorder = Color(0xFF343744);
  static const Color darkSelectedNav = Color(0x240A84FF);
  static const Color darkSelectedCard = Color(0xFF1B2738);
  static const Color darkHover = Color(0xFF24262E);
  static const Color darkBanner = Color(0xFF20242E);
  static const Color darkBannerBorder = Color(0xFF31394B);
  static const Color darkAttachment = Color(0xFF22242B);
  static const Color darkAttachmentBorder = Color(0xFF323540);
  static const Color darkDanger = Color(0xFFFF453A);
  static const Color darkStatusOnline = Color(0xFF30D158);
  static const Color darkStatusUnread = Color(0xFF0A84FF);

  // --- Light Theme Colors (Apple-inspired Soft Neutral) ---
  static const Color lightPage = Color(0xFFF6F7F9);
  static const Color lightSurface = Color(0xFFF2F4F7);
  static const Color lightContent = Color(0xFFFFFFFF);
  static const Color lightSoft = Color(0xFFECEFF4);
  static const Color lightLine = Color(0xFFE5E7EB);
  static const Color lightBorder = Color(0xFFE4E7EC);
  static const Color lightText = Color(0xFF14171A);
  static const Color lightTextSecondary = Color(0xFF475467);
  static const Color lightMuted = Color(0xFF667085);
  static const Color lightAccent = Color(0xFF007AFF); // Restrained System Blue
  static const Color lightAccentHover = Color(0xFF0062CC);
  static const Color lightActionText = Color(0xFFFFFFFF);
  static const Color lightTopEdge = Color(0xB3FFFFFF);
  static const Color lightGlassTint = Color(0xF2F2F4F7);
  static const Color lightGlassContent = Color(0xFAFFFFFF);
  static const Color lightSearch = Color(0xFFFFFFFF);
  static const Color lightSearchBorder = Color(0xFFD0D5DD);
  static const Color lightSelectedNav = Color(0x1A007AFF);
  static const Color lightSelectedCard = Color(0xFFEEF4FF);
  static const Color lightHover = Color(0xFFF1F4F9);
  static const Color lightBanner = Color(0xFFF5F8FF);
  static const Color lightBannerBorder = Color(0xFFD8E6FE);
  static const Color lightAttachment = Color(0xFFF8FAFC);
  static const Color lightAttachmentBorder = Color(0xFFE4E7EC);
  static const Color lightDanger = Color(0xFFFF3B30);
  static const Color lightStatusOnline = Color(0xFF34C759);
  static const Color lightStatusUnread = Color(0xFF007AFF);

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
    soft: Color(0xFF0A0A0C),
    line: Color(0xFF1F1F24),
    border: Color(0xFF1F1F24),
    text: Color(0xFFFFFFFF),
    textSecondary: Color(0xFFB0B3B8),
    muted: Color(0xFF71717A),
    accent: CelestialColors.darkAccent,
    accentHover: CelestialColors.darkAccentHover,
    actionText: Color(0xFFFFFFFF),
    topEdge: Color(0x1AFFFFFF),
    glassTint: Color(0xF0050507),
    glassContent: Color(0xF508080A),
    search: Color(0xFF0C0C0F),
    searchBorder: Color(0xFF282830),
    selectedNav: Color(0xFF14161D),
    selectedCard: Color(0xFF111824),
    hover: Color(0xFF121216),
    banner: Color(0xFF0B0D12),
    bannerBorder: Color(0xFF242630),
    attachment: Color(0xFF0C0C0F),
    attachmentBorder: Color(0xFF22222A),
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
