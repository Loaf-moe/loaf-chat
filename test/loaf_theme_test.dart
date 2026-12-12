import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:loaf_native/ui/theme/appearance.dart';
import 'package:loaf_native/ui/theme/loaf_theme.dart';

/// Lora and Outfit are variable fonts whose default instance is the lightest
/// weight. Flutter does not drive the `wght` axis from [TextStyle.fontWeight],
/// so a style missing its `fontVariations` renders hairline-thin and nothing
/// else catches it. These assertions are that catch.
void main() {
  test('variable-font styles carry a wght variation matching their weight', () {
    for (final weight in [300, 400, 500, 600, 700]) {
      for (final style in [loafBody(15, weight), loafDisplay(17, weight)]) {
        expect(style.fontWeight?.value, weight);
        expect(
          style.fontVariations,
          contains(FontVariation('wght', weight.toDouble())),
          reason: '$style is missing its wght axis and will render as Thin',
        );
      }
    }
  });

  test('every themed text style sets its weight axis', () {
    for (final theme in [loafLightTheme(), loafDarkTheme(), loafNihonTheme()]) {
      final styles = <TextStyle?>[
        theme.textTheme.displaySmall,
        theme.textTheme.headlineMedium,
        theme.textTheme.headlineSmall,
        theme.textTheme.titleLarge,
        theme.textTheme.titleMedium,
        theme.textTheme.titleSmall,
        theme.textTheme.bodyLarge,
        theme.textTheme.bodyMedium,
        theme.textTheme.bodySmall,
        theme.textTheme.labelLarge,
        theme.textTheme.labelMedium,
        theme.textTheme.labelSmall,
      ];
      for (final style in styles) {
        expect(style, isNotNull);
        expect(
          style!.fontVariations,
          contains(FontVariation('wght', style.fontWeight!.value.toDouble())),
          reason: 'copyWith dropped the wght axis for $style',
        );
      }
    }
  });

  test('both themes expose LoafTokens', () {
    expect(loafLightTheme().extension<LoafTokens>(), isNotNull);
    expect(loafDarkTheme().extension<LoafTokens>(), isNotNull);
  });

  test('only 日本 asks for sakura', () {
    LoafDecor decor(ThemeData t) => t.extension<LoafTokens>()!.decor;
    expect(decor(loafLightTheme()), LoafDecor.none);
    expect(decor(loafDarkTheme()), LoafDecor.none);
    expect(decor(loafNihonTheme()), LoafDecor.sakura);
  });

  test('light and dark are the Matcha palette', () {
    final light = loafLightTheme().extension<LoafTokens>()!;
    final dark = loafDarkTheme().extension<LoafTokens>()!;
    expect(light.page, const Color(0xFFF7F5EA));
    expect(light.textStrong, const Color(0xFF1F3A2D));
    expect(light.accent, const Color(0xFFBE4628));
    expect(dark.page, const Color(0xFF0F1F18));
    expect(dark.accent, const Color(0xFFF0876B));
    // The dark terracotta is light, so what sits on it is dark.
    expect(dark.textOnAccent, const Color(0xFF260C04));
  });

  test('日本 is the artifact plum, dark', () {
    final t = loafNihonTheme();
    final tokens = t.extension<LoafTokens>()!;
    expect(t.brightness, Brightness.dark);
    expect(tokens.page, const Color(0xFF1F1A1D));
    expect(tokens.accent, const Color(0xFFF29BB5));
  });

  test('loafTheme maps each id to its palette', () {
    expect(
      loafTheme(LoafThemeId.nihon).extension<LoafTokens>()!.decor,
      LoafDecor.sakura,
    );
    expect(
      loafTheme(LoafThemeId.loafDark).extension<LoafTokens>()!.page,
      loafDarkTheme().extension<LoafTokens>()!.page,
    );
  });

  test('decor switches halfway through a theme lerp', () {
    final dark = loafDarkTheme().extension<LoafTokens>()!;
    final nihon = loafNihonTheme().extension<LoafTokens>()!;
    expect(dark.lerp(nihon, 0.4).decor, LoafDecor.none);
    expect(dark.lerp(nihon, 0.6).decor, LoafDecor.sakura);
  });
}
