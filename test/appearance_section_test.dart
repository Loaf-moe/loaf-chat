import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:loaf_native/ui/settings/appearance_section.dart';
import 'package:loaf_native/ui/theme/appearance.dart';
import 'package:loaf_native/ui/theme/loaf_theme.dart';
import 'package:loaf_native/util/json_store.dart';

/// Returns the controller so each test can unmount, then dispose it.
Future<AppearanceController> _pump(
  WidgetTester tester, {
  AppearanceSettings settings = const AppearanceSettings(),
  bool reduceMotionByDefault = false,
}) async {
  final c = AppearanceController(
    store: MemoryStore<AppearanceSettings>(),
    settings: settings,
    reduceMotionByDefault: reduceMotionByDefault,
  );
  await tester.pumpWidget(
    MaterialApp(
      theme: loafDarkTheme(),
      home: Scaffold(body: AppearanceSection(controller: c)),
    ),
  );
  return c;
}

Future<void> _done(WidgetTester tester, AppearanceController c) async {
  await tester.pumpWidget(const SizedBox());
  c.dispose();
}

void main() {
  testWidgets('offers both themes by name', (tester) async {
    final c = await _pump(tester);
    expect(find.text('Loaf Dark'), findsOneWidget);
    expect(find.text('日本'), findsOneWidget);
    await _done(tester, c);
  });

  testWidgets('tapping a theme picks it', (tester) async {
    final c = await _pump(tester);
    await tester.tap(find.text('日本'));
    await tester.pump();
    expect(c.chosen, LoafThemeId.nihon);
    await _done(tester, c);
  });

  testWidgets('the external content box drives its flag, on to begin with', (
    tester,
  ) async {
    final c = await _pump(tester);
    expect(tester.widget<Checkbox>(find.byType(Checkbox).last).value, isTrue);
    await tester.tap(find.text('external content'));
    await tester.pump();
    expect(c.externalMedia, isFalse);
    expect(tester.widget<Checkbox>(find.byType(Checkbox).last).value, isFalse);
    await _done(tester, c);
  });

  testWidgets('the reduce motion box shows the default and drives the flag', (
    tester,
  ) async {
    final c = await _pump(tester, reduceMotionByDefault: true);
    Checkbox box() => tester.widget<Checkbox>(
      find.descendant(
        of: find.ancestor(
          of: find.text('reduce motion'),
          matching: find.byType(InkWell),
        ),
        matching: find.byType(Checkbox),
      ),
    );
    expect(box().value, isTrue);
    await tester.tap(find.text('reduce motion'));
    await tester.pump();
    expect(c.reduceMotion, isFalse);
    expect(box().value, isFalse);
    await _done(tester, c);
  });
}
