import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:loaf_native/ui/theme/loaf_theme.dart';
import 'package:loaf_native/ui/widgets/loaf_logo.dart';

void main() {
  testWidgets('the mark keeps the 59 by 46.5 box of its outline', (
    tester,
  ) async {
    await tester.pumpWidget(
      const Center(
        child: LoafMark(
          width: 118,
          cat: Color(0xFF1F3A2D),
          dot: Color(0xFFBE4628),
        ),
      ),
    );
    expect(tester.getSize(find.byType(LoafMark)), const Size(118, 93));
  });

  testWidgets('the tile holds a mark two thirds of its width', (tester) async {
    final colors = loafDarkTheme().extension<LoafTokens>()!.logo;
    await tester.pumpWidget(
      Center(child: LoafIconTile(size: 100, colors: colors)),
    );
    expect(tester.getSize(find.byType(LoafIconTile)), const Size(100, 100));
    expect(tester.getSize(find.byType(LoafMark)).width, 66);
  });

  test('the tile is forest on light grounds and cream on dark ones', () {
    final light = loafLightTheme().extension<LoafTokens>()!;
    final dark = loafDarkTheme().extension<LoafTokens>()!;
    expect(light.logo.tile, const Color(0xFF1F3A2D));
    expect(dark.logo.tile, const Color(0xFFF7F5EA));
    // The rail is forest in both themes, so its tile is cream in both.
    expect(light.logoOnRail.tile, const Color(0xFFF7F5EA));
    expect(dark.logoOnRail.tile, const Color(0xFFF7F5EA));
  });
}
