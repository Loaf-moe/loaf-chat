import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:loaf_native/ui/theme/appearance.dart';
import 'package:loaf_native/util/json_store.dart';

class _BrokenStore implements Store<AppearanceSettings> {
  @override
  Future<AppearanceSettings?> load() async => null;
  @override
  Future<void> save(AppearanceSettings settings) =>
      Future.error(const FileSystemException('read-only'));
}

void main() {
  group('AppearanceController', () {
    AppearanceController make({
      AppearanceSettings settings = const AppearanceSettings(),
      Store<AppearanceSettings>? store,
      bool reduceMotionByDefault = false,
    }) {
      final c = AppearanceController(
        store: store ?? MemoryStore<AppearanceSettings>(),
        settings: settings,
        reduceMotionByDefault: reduceMotionByDefault,
      );
      addTearDown(c.dispose);
      return c;
    }

    test('defaults to Loaf Dark', () {
      expect(make().chosen, LoafThemeId.loafDark);
    });

    test('the pick applies in October, when 日本 once took over', () {
      // An old file may still carry the flag that let the season win.
      final c = make(
        settings: AppearanceSettings.fromJson(const {
          'theme': 'loafDark',
          'easterEggs': true,
        }),
      );
      expect(c.chosen, LoafThemeId.loafDark);
    });

    test('external content is on by default, and the choice is kept', () {
      final store = MemoryStore<AppearanceSettings>();
      final c = make(store: store);
      expect(c.externalMedia, isTrue);
      expect(c.externalMediaListenable.value, isTrue);
      c.setExternalMedia(false);
      expect(c.externalMedia, isFalse);
      expect(c.externalMediaListenable.value, isFalse);
      expect(store.saved?.externalMedia, isFalse);
      // The other settings ride along unchanged.
      c.choose(LoafThemeId.nihon);
      expect(store.saved?.theme, LoafThemeId.nihon);
      expect(store.saved?.externalMedia, isFalse);
    });

    test('changes notify and save', () async {
      final store = MemoryStore<AppearanceSettings>();
      final c = make(store: store);
      var heard = 0;
      c.addListener(() => heard++);

      c.choose(LoafThemeId.nihon);
      await Future<void>.delayed(Duration.zero);

      expect(heard, 1);
      expect(c.chosen, LoafThemeId.nihon);
      expect(store.saved?.theme, LoafThemeId.nihon);
    });

    test('choosing what is already chosen changes nothing', () {
      final c = make();
      var heard = 0;
      c.addListener(() => heard++);
      c.choose(LoafThemeId.loafDark);
      expect(heard, 0);
    });

    test('a store that cannot save still applies the pick', () async {
      final c = make(store: _BrokenStore());
      c.choose(LoafThemeId.nihon);
      await Future<void>.delayed(Duration.zero);
      expect(c.chosen, LoafThemeId.nihon);
    });

    group('reduce motion', () {
      test('off by default', () {
        expect(make().reduceMotion, isFalse);
      });

      test('never chosen, it follows the device default', () {
        final c = make(reduceMotionByDefault: true);
        expect(c.reduceMotion, isTrue);
      });

      for (final (chosen, byDefault) in [(false, true), (true, false)]) {
        test('chosen $chosen beats a default of $byDefault', () {
          final c = make(
            settings: AppearanceSettings(reduceMotion: chosen),
            reduceMotionByDefault: byDefault,
          );
          expect(c.reduceMotion, chosen);
        });
      }

      test('setting it notifies and saves', () async {
        final store = MemoryStore<AppearanceSettings>();
        final c = make(store: store);
        var heard = 0;
        c.addListener(() => heard++);
        c.setReduceMotion(true);
        await Future<void>.delayed(Duration.zero);
        expect(heard, 1);
        expect(c.reduceMotion, isTrue);
        expect(store.saved?.reduceMotion, isTrue);
      });

      test('picking what the default already gives keeps the choice', () {
        final store = MemoryStore<AppearanceSettings>();
        final c = make(store: store, reduceMotionByDefault: true);
        c.setReduceMotion(true);
        expect(store.saved?.reduceMotion, isTrue);
      });

      test('picking it again changes nothing', () {
        final c = make(settings: const AppearanceSettings(reduceMotion: true));
        var heard = 0;
        c.addListener(() => heard++);
        c.setReduceMotion(true);
        expect(heard, 0);
      });

      test('load keeps a saved choice over the default', () async {
        final c = await AppearanceController.load(
          MemoryStore<AppearanceSettings>(
            const AppearanceSettings(reduceMotion: false),
          ),
          reduceMotionByDefault: true,
        );
        addTearDown(c.dispose);
        expect(c.reduceMotion, isFalse);
      });
    });

    test('load restores what was saved', () async {
      final c = await AppearanceController.load(
        MemoryStore<AppearanceSettings>(
          const AppearanceSettings(theme: LoafThemeId.nihon),
        ),
      );
      addTearDown(c.dispose);
      expect(c.chosen, LoafThemeId.nihon);
    });
  });

  group('appearance settings in a file', () {
    late Directory dir;
    setUp(() => dir = Directory.systemTemp.createTempSync('appearance'));
    tearDown(() => dir.deleteSync(recursive: true));

    File file() => File('${dir.path}/appearance.json');

    test('round-trips', () async {
      final store = JsonFileStore(file(), AppearanceSettings.fromJson);
      await store.save(const AppearanceSettings(theme: LoafThemeId.nihon));
      final back = await JsonFileStore(
        file(),
        AppearanceSettings.fromJson,
      ).load();
      expect(back?.theme, LoafThemeId.nihon);
    });

    test('a missing file loads as nothing', () async {
      expect(
        await JsonFileStore(file(), AppearanceSettings.fromJson).load(),
        isNull,
      );
    });

    test('a garbage file loads as nothing', () async {
      file().writeAsStringSync('{not json');
      expect(
        await JsonFileStore(file(), AppearanceSettings.fromJson).load(),
        isNull,
      );
    });

    test('a motion choice round-trips', () async {
      for (final on in [true, false]) {
        await JsonFileStore(
          file(),
          AppearanceSettings.fromJson,
        ).save(AppearanceSettings(reduceMotion: on));
        final back = await JsonFileStore(
          file(),
          AppearanceSettings.fromJson,
        ).load();
        expect(back?.reduceMotion, on);
      }
    });

    test('no motion choice is written as none, and read back as none', () {
      expect(
        const AppearanceSettings().toJson(),
        isNot(contains('reduceMotion')),
      );
      expect(AppearanceSettings.fromJson(const {}).reduceMotion, isNull);
    });

    test('a mistyped motion choice reads as none', () {
      final back = AppearanceSettings.fromJson(const {'reduceMotion': 'yes'});
      expect(back.reduceMotion, isNull);
    });

    test('unknown or mistyped fields fall back to the defaults', () async {
      file().writeAsStringSync(
        '{"theme": "vaporwave", "externalMedia": "yes"}',
      );
      final back = await JsonFileStore(
        file(),
        AppearanceSettings.fromJson,
      ).load();
      expect(back?.theme, LoafThemeId.loafDark);
      expect(back?.externalMedia, isTrue);
    });
  });
}
