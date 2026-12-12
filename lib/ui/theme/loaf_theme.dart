/// The Loaf design system, ported to Flutter.
///
/// Source of truth is the design system's `tokens.json`. Colours, shadows and
/// form come from there, with a light and a dark value for every semantic
/// token.
library;

import 'package:flutter/material.dart';

import 'appearance.dart';

// ── Brand constants ────────────────────────────────────────────────────────
// Straight from tokens.json, named as they are there. Do not use these
// directly in widgets — read them off [LoafTokens] so every theme works.

const _forest900 = Color(0xFF0F1F18);
const _forest700 = Color(0xFF1F3A2D);
const _terracotta500 = Color(0xFFD2715A);
const _terracotta300 = Color(0xFFE5A595);
const _cream100 = Color(0xFFF7F5EA);
const _cream200 = Color(0xFFECEAD9);
const _white = Color(0xFFFFFFFF);

// 日本 keeps the amber it was drawn with.
const _nihonIdle = Color(0xFFD97B2A);

// ── Form ───────────────────────────────────────────────────────────────────
// Radius and spacing do not vary by theme, so they are plain constants.

/// Corner radii. This brand is rounded: pills for actions, rounded-xl cards.
abstract final class LoafRadius {
  static const sm = 4.0;
  static const md = 8.0;
  static const lg = 12.0;
  static const xl = 16.0;
  static const xxl = 22.0;
  static const xxxl = 28.0;
  static const full = 9999.0;
}

/// 4px base grid.
abstract final class LoafSpace {
  static const x1 = 4.0;
  static const x2 = 8.0;
  static const x3 = 12.0;
  static const x4 = 16.0;
  static const x5 = 20.0;
  static const x6 = 24.0;
  static const x8 = 32.0;
  static const x10 = 40.0;
  static const x12 = 48.0;
  static const x16 = 64.0;
}

/// Shell metrics, from the design system's `ui_kits/app` desktop shell.
abstract final class LoafShell {
  static const railWidth = 76.0;
  static const sidebarWidth = 268.0;
  static const memberListWidth = 240.0;
}

/// Press animation: buttons shrink slightly and drop their shadow.
abstract final class LoafMotion {
  static const fast = Duration(milliseconds: 120);
  static const normal = Duration(milliseconds: 200);
  static const pressScale = 0.985;
  static const iconPressScale = 0.9;
  static const ease = Curves.easeOut;
}

// ── Typography ─────────────────────────────────────────────────────────────

/// Lora and Outfit are variable fonts. Flutter does **not** drive a variable
/// weight axis from [TextStyle.fontWeight] alone — without an explicit
/// `wght` variation the renderer uses the file's default instance, which for
/// Outfit is Thin. Every text style in the app is built here so no call site
/// has to remember that.
TextStyle _variable(
  String family,
  double size,
  int weight, {
  double? height,
  double? letterSpacing,
  FontStyle? style,
}) => TextStyle(
  fontFamily: family,
  fontSize: size,
  fontWeight: FontWeight.values.firstWhere((w) => w.value == weight),
  fontVariations: [FontVariation('wght', weight.toDouble())],
  height: height,
  // Outfit declares a 1.000em ascent against a 0.260em descent, and Flutter's
  // default proportional leading splits a line's slack in that same ratio —
  // which drops the visible glyphs below the optical centre of their box.
  // Even leading splits the slack equally and makes centred text look centred.
  leadingDistribution: TextLeadingDistribution.even,
  letterSpacing: letterSpacing,
  fontStyle: style,
);

/// Outfit — the UI face. Everything that is not a heading or code.
TextStyle loafBody(double size, int weight, {double? height}) =>
    _variable('Outfit', size, weight, height: height);

/// Lora — warm display serif, for headings and space names.
TextStyle loafDisplay(
  double size,
  int weight, {
  double? height,
  FontStyle? style,
}) => _variable(
  'Lora',
  size,
  weight,
  height: height,
  letterSpacing: -0.02 * size,
  style: style,
);

/// IBM Plex Mono — code and other tool surfaces. Static weights, so no
/// variation axis is needed.
TextStyle loafMono(double size, {FontWeight weight = FontWeight.w400}) =>
    TextStyle(
      fontFamily: 'IBM Plex Mono',
      fontSize: size,
      fontWeight: weight,
      leadingDistribution: TextLeadingDistribution.even,
    );

/// What a theme draws besides colour. Widgets that decorate read this off
/// [LoafTokens], so they follow the theme without knowing why it is on.
enum LoafDecor { none, sakura }

/// The app icon's three colours: the tile, the cat on it, and the dot.
@immutable
class LoafLogoColors {
  const LoafLogoColors({
    required this.tile,
    required this.glyph,
    required this.dot,
  });

  final Color tile;
  final Color glyph;
  final Color dot;

  static LoafLogoColors lerp(LoafLogoColors a, LoafLogoColors b, double t) =>
      LoafLogoColors(
        tile: Color.lerp(a.tile, b.tile, t)!,
        glyph: Color.lerp(a.glyph, b.glyph, t)!,
        dot: Color.lerp(a.dot, b.dot, t)!,
      );
}

// The design system's logo-tile, logo-glyph and logo-dot: a forest tile on
// light grounds, a cream tile on dark ones.
const _logoOnLight = LoafLogoColors(
  tile: _forest700,
  glyph: _cream100,
  dot: Color(0xFFE0694A),
);
const _logoOnDark = LoafLogoColors(
  tile: _cream100,
  glyph: _forest700,
  dot: Color(0xFFBE4628),
);
const _nihonLogo = LoafLogoColors(
  tile: Color(0xFFF6E9EC),
  glyph: Color(0xFF140F12),
  dot: Color(0xFFF29BB5),
);

// ── Theme extension ────────────────────────────────────────────────────────

/// The brand colours Material's [ColorScheme] has no slot for: the rail, the
/// sidebar, the three text weights, and the forest-tinted shadows.
@immutable
class LoafTokens extends ThemeExtension<LoafTokens> {
  const LoafTokens({
    required this.rail,
    required this.onRail,
    required this.sidebar,
    required this.page,
    required this.sunken,
    required this.card,
    required this.border,
    required this.borderStrong,
    required this.textStrong,
    required this.textBody,
    required this.textMuted,
    required this.textOnAccent,
    required this.accent,
    required this.accentHover,
    required this.accentSoft,
    required this.nameModerator,
    required this.online,
    required this.idle,
    required this.danger,
    required this.logo,
    required this.logoOnRail,
    required this.shadowSm,
    required this.shadowMd,
    required this.shadowLg,
    required this.shadowAccent,
    this.decor = LoafDecor.none,
  });

  /// Spaces rail. The design system's surface-ink: a bold forest panel in
  /// both themes.
  final Color rail;

  /// Foreground for anything sitting on the rail. Cream in both themes,
  /// because the rail itself is forest in both.
  final Color onRail;

  /// Channel list. A step deeper than [page] in both themes.
  final Color sidebar;

  /// The channel you are reading.
  final Color page;

  /// Recessed fills: search fields, empty states.
  final Color sunken;

  /// Raised fills: cards, the active list item, menus.
  final Color card;

  final Color border;
  final Color borderStrong;

  final Color textStrong;
  final Color textBody;
  final Color textMuted;
  final Color textOnAccent;

  /// Terracotta. Reserved and precious: send button, unread badges, the
  /// active channel accent, the logo dot. One terracotta moment per zone.
  final Color accent;
  final Color accentHover;
  final Color accentSoft;

  /// Moderator name colour: a softer step of the accent ramp, so power level
  /// stays within the brand's single warm hue. Admins wear [accent] itself.
  /// Resolve names through `nameColor` rather than reading this directly.
  final Color nameModerator;

  final Color online;

  /// Presence: away. The design system's warning.
  final Color idle;

  /// Errors and destructive actions. A true red, cooler than [accent].
  final Color danger;

  /// The app icon where it sits on [page].
  final LoafLogoColors logo;

  /// The app icon where it sits on [rail].
  final LoafLogoColors logoOnRail;

  final List<BoxShadow> shadowSm;
  final List<BoxShadow> shadowMd;
  final List<BoxShadow> shadowLg;
  final List<BoxShadow> shadowAccent;

  /// Extra drawing the theme asks for: petals and a train for 日本.
  final LoafDecor decor;

  static LoafTokens of(BuildContext context) =>
      Theme.of(context).extension<LoafTokens>()!;

  @override
  LoafTokens copyWith({
    Color? rail,
    Color? onRail,
    Color? sidebar,
    Color? page,
    Color? sunken,
    Color? card,
    Color? border,
    Color? borderStrong,
    Color? textStrong,
    Color? textBody,
    Color? textMuted,
    Color? textOnAccent,
    Color? accent,
    Color? accentHover,
    Color? accentSoft,
    Color? nameModerator,
    Color? online,
    Color? idle,
    Color? danger,
    LoafLogoColors? logo,
    LoafLogoColors? logoOnRail,
    List<BoxShadow>? shadowSm,
    List<BoxShadow>? shadowMd,
    List<BoxShadow>? shadowLg,
    List<BoxShadow>? shadowAccent,
    LoafDecor? decor,
  }) => LoafTokens(
    rail: rail ?? this.rail,
    onRail: onRail ?? this.onRail,
    sidebar: sidebar ?? this.sidebar,
    page: page ?? this.page,
    sunken: sunken ?? this.sunken,
    card: card ?? this.card,
    border: border ?? this.border,
    borderStrong: borderStrong ?? this.borderStrong,
    textStrong: textStrong ?? this.textStrong,
    textBody: textBody ?? this.textBody,
    textMuted: textMuted ?? this.textMuted,
    textOnAccent: textOnAccent ?? this.textOnAccent,
    accent: accent ?? this.accent,
    accentHover: accentHover ?? this.accentHover,
    accentSoft: accentSoft ?? this.accentSoft,
    nameModerator: nameModerator ?? this.nameModerator,
    online: online ?? this.online,
    idle: idle ?? this.idle,
    danger: danger ?? this.danger,
    logo: logo ?? this.logo,
    logoOnRail: logoOnRail ?? this.logoOnRail,
    shadowSm: shadowSm ?? this.shadowSm,
    shadowMd: shadowMd ?? this.shadowMd,
    shadowLg: shadowLg ?? this.shadowLg,
    shadowAccent: shadowAccent ?? this.shadowAccent,
    decor: decor ?? this.decor,
  );

  @override
  LoafTokens lerp(LoafTokens? other, double t) {
    if (other == null) return this;
    Color c(Color a, Color b) => Color.lerp(a, b, t)!;
    List<BoxShadow> s(List<BoxShadow> a, List<BoxShadow> b) =>
        BoxShadow.lerpList(a, b, t)!;
    return LoafTokens(
      rail: c(rail, other.rail),
      onRail: c(onRail, other.onRail),
      sidebar: c(sidebar, other.sidebar),
      page: c(page, other.page),
      sunken: c(sunken, other.sunken),
      card: c(card, other.card),
      border: c(border, other.border),
      borderStrong: c(borderStrong, other.borderStrong),
      textStrong: c(textStrong, other.textStrong),
      textBody: c(textBody, other.textBody),
      textMuted: c(textMuted, other.textMuted),
      textOnAccent: c(textOnAccent, other.textOnAccent),
      accent: c(accent, other.accent),
      accentHover: c(accentHover, other.accentHover),
      accentSoft: c(accentSoft, other.accentSoft),
      nameModerator: c(nameModerator, other.nameModerator),
      online: c(online, other.online),
      idle: c(idle, other.idle),
      danger: c(danger, other.danger),
      logo: LoafLogoColors.lerp(logo, other.logo, t),
      logoOnRail: LoafLogoColors.lerp(logoOnRail, other.logoOnRail, t),
      shadowSm: s(shadowSm, other.shadowSm),
      shadowMd: s(shadowMd, other.shadowMd),
      shadowLg: s(shadowLg, other.shadowLg),
      shadowAccent: s(shadowAccent, other.shadowAccent),
      // An enum can't be blended; it flips halfway, like Material does for
      // its own enums.
      decor: t < 0.5 ? decor : other.decor,
    );
  }
}

// ── Themes ─────────────────────────────────────────────────────────────────

const _lightTokens = LoafTokens(
  rail: _forest700,
  onRail: _cream100,
  sidebar: _cream200,
  page: _cream100,
  sunken: _cream200,
  card: _white,
  border: Color(0xFFE2E0CF),
  borderStrong: Color(0xFF738679),
  textStrong: _forest700,
  textBody: Color(0xFF44594D),
  textMuted: Color(0xFF586B61),
  textOnAccent: _white,
  accent: Color(0xFFBE4628),
  accentHover: Color(0xFF9D3A21),
  accentSoft: Color(0xFFF9E0D8),
  nameModerator: _terracotta500,
  online: Color(0xFF176B61),
  idle: Color(0xFF96500F),
  danger: Color(0xFFB81F1F),
  logo: _logoOnLight,
  logoOnRail: _logoOnDark,
  shadowSm: [
    BoxShadow(color: Color(0x141F3A2D), blurRadius: 3, offset: Offset(0, 1)),
  ],
  shadowMd: [
    BoxShadow(color: Color(0x1A1F3A2D), blurRadius: 12, offset: Offset(0, 4)),
  ],
  shadowLg: [
    BoxShadow(color: Color(0x1F1F3A2D), blurRadius: 24, offset: Offset(0, 8)),
  ],
  shadowAccent: [
    BoxShadow(color: Color(0x59C2492B), blurRadius: 16, offset: Offset(0, 4)),
  ],
);

// Dark is forest green, not black: the page is the deepest forest and
// surfaces get lighter as they rise. Shadows barely read on dark surfaces,
// so they are a soft black lift.
const _darkTokens = LoafTokens(
  rail: Color(0xFF234235),
  onRail: _cream100,
  sidebar: Color(0xFF0A1611),
  page: _forest900,
  sunken: Color(0xFF0A1611),
  card: Color(0xFF183026),
  border: Color(0xFF234235),
  borderStrong: Color(0xFF6F8A7C),
  textStrong: _cream100,
  textBody: Color(0xFFD3D8CC),
  textMuted: Color(0xFF9DB0A4),
  textOnAccent: Color(0xFF260C04),
  accent: Color(0xFFF0876B),
  accentHover: Color(0xFFF4A38C),
  accentSoft: Color(0xFF4A2014),
  nameModerator: _terracotta300,
  online: Color(0xFF5CC4B3),
  idle: Color(0xFFE8A55A),
  danger: Color(0xFFF58079),
  logo: _logoOnDark,
  logoOnRail: _logoOnDark,
  shadowSm: [
    BoxShadow(color: Color(0x66000000), blurRadius: 3, offset: Offset(0, 1)),
  ],
  shadowMd: [
    BoxShadow(color: Color(0x73000000), blurRadius: 12, offset: Offset(0, 4)),
  ],
  shadowLg: [
    BoxShadow(color: Color(0x80000000), blurRadius: 24, offset: Offset(0, 8)),
  ],
  shadowAccent: [
    BoxShadow(color: Color(0x40F0876B), blurRadius: 16, offset: Offset(0, 4)),
  ],
);

// 日本: the dark plum of the "日本 Again" trip checklist. Pink leads where
// Loaf leads with red, and dark ink sits on it because white on pink is too
// faint to read. Surfaces darken towards the edges.
const _nihonTokens = LoafTokens(
  rail: Color(0xFF140F12),
  onRail: Color(0xFFF6E9EC),
  sidebar: Color(0xFF191417),
  page: Color(0xFF1F1A1D),
  sunken: Color(0xFF171215),
  card: Color(0xFF2A2327),
  border: Color(0xFF3D3237),
  borderStrong: Color(0xFF4D3F45),
  textStrong: Color(0xFFF6E9EC),
  textBody: Color(0xFFE6D3D8),
  textMuted: Color(0xFFBFA6AD),
  textOnAccent: Color(0xFF1F1A1D),
  accent: Color(0xFFF29BB5),
  accentHover: Color(0xFFFF6B73),
  accentSoft: Color(0xFF3A2A31),
  nameModerator: Color(0xFFFF6B73),
  online: Color(0xFFA9C88A),
  idle: _nihonIdle,
  danger: Color(0xFFEF4444),
  logo: _nihonLogo,
  logoOnRail: _nihonLogo,
  shadowSm: [
    BoxShadow(color: Color(0x40000000), blurRadius: 3, offset: Offset(0, 1)),
  ],
  shadowMd: [
    BoxShadow(color: Color(0x4D000000), blurRadius: 12, offset: Offset(0, 4)),
  ],
  shadowLg: [
    BoxShadow(color: Color(0x59000000), blurRadius: 24, offset: Offset(0, 8)),
  ],
  shadowAccent: [
    BoxShadow(color: Color(0x59F29BB5), blurRadius: 16, offset: Offset(0, 4)),
  ],
  decor: LoafDecor.sakura,
);

TextTheme _textTheme(LoafTokens t) => TextTheme(
  // Lora, for headings and space names.
  displaySmall: loafDisplay(30, 600, height: 1.1).copyWith(color: t.textStrong),
  headlineMedium: loafDisplay(
    24,
    600,
    height: 1.1,
  ).copyWith(color: t.textStrong),
  headlineSmall: loafDisplay(
    20,
    600,
    height: 1.3,
  ).copyWith(color: t.textStrong),
  titleLarge: loafDisplay(17, 600, height: 1.3).copyWith(color: t.textStrong),
  // Outfit, for everything else.
  titleMedium: loafBody(15, 600, height: 1.3).copyWith(color: t.textStrong),
  titleSmall: loafBody(13, 600, height: 1.3).copyWith(color: t.textStrong),
  bodyLarge: loafBody(15, 400, height: 1.5).copyWith(color: t.textBody),
  bodyMedium: loafBody(15, 400, height: 1.5).copyWith(color: t.textBody),
  bodySmall: loafBody(13, 400, height: 1.5).copyWith(color: t.textMuted),
  labelLarge: loafBody(15, 500, height: 1.3).copyWith(color: t.textStrong),
  labelMedium: loafBody(13, 500, height: 1.3).copyWith(color: t.textBody),
  labelSmall: loafBody(11, 500, height: 1.3).copyWith(color: t.textMuted),
);

ThemeData _theme(
  LoafTokens t,
  Brightness brightness, {
  Color? secondary,
  Color? onSecondary,
}) {
  final text = _textTheme(t);
  return ThemeData(
    brightness: brightness,
    fontFamily: 'Outfit',
    scaffoldBackgroundColor: t.page,
    canvasColor: t.page,
    dividerColor: t.border,
    extensions: [t],
    textTheme: text,
    colorScheme: ColorScheme(
      brightness: brightness,
      primary: t.accent,
      onPrimary: t.textOnAccent,
      secondary: secondary ?? t.rail,
      onSecondary: onSecondary ?? t.onRail,
      error: t.danger,
      onError: t.textOnAccent,
      surface: t.page,
      onSurface: t.textStrong,
      surfaceContainerLow: t.sidebar,
      surfaceContainerHighest: t.card,
      outline: t.border,
      tertiary: t.idle,
      onTertiary: t.textOnAccent,
    ),
    iconTheme: IconThemeData(color: t.textBody, size: 20),
    dividerTheme: DividerThemeData(color: t.border, thickness: 1, space: 1),
    splashFactory: InkSparkle.splashFactory,
  );
}

ThemeData loafLightTheme() => _theme(_lightTokens, Brightness.light);
ThemeData loafDarkTheme() => _theme(_darkTokens, Brightness.dark);

// 日本 takes its secondary from its own surfaces.
ThemeData loafNihonTheme() => _theme(
  _nihonTokens,
  Brightness.dark,
  secondary: _nihonTokens.card,
  onSecondary: _nihonTokens.textStrong,
);

/// The theme settings means by [id].
ThemeData loafTheme(LoafThemeId id) => switch (id) {
  LoafThemeId.loafDark => loafDarkTheme(),
  LoafThemeId.nihon => loafNihonTheme(),
};
