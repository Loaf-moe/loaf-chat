/// Which theme loaf chat wears: the one picked in settings.
///
/// The pick, the media flag and the motion choice are saved to a small JSON file
/// beside the account's database, and restored before the first frame so
/// the app never flashes the wrong palette.
library;

import 'package:flutter/widgets.dart';

import '../../util/json_store.dart';

enum LoafThemeId {
  loafDark('Loaf Dark'),
  nihon('日本');

  const LoafThemeId(this.label);

  final String label;
}

@immutable
class AppearanceSettings implements Jsonable {
  const AppearanceSettings({
    this.theme = LoafThemeId.loafDark,
    this.externalMedia = true,
    this.reduceMotion,
  });

  /// Anything unreadable falls back to that field's default, so a
  /// hand-edited file degrades instead of failing.
  factory AppearanceSettings.fromJson(Object? json) {
    if (json is! Map) return const AppearanceSettings();
    final external = json['externalMedia'];
    final motion = json['reduceMotion'];
    return AppearanceSettings(
      theme:
          LoafThemeId.values
              .where((t) => t.name == json['theme'])
              .firstOrNull ??
          LoafThemeId.loafDark,
      externalMedia: external is bool ? external : true,
      reduceMotion: motion is bool ? motion : null,
    );
  }

  final LoafThemeId theme;

  /// Whether pictures, video and files a bridge links to on other sites are
  /// fetched and shown, and links previewed by the homeserver. Never in an
  /// encrypted room, whatever this says.
  final bool externalMedia;

  /// Null until chosen: the device's default applies.
  final bool? reduceMotion;

  AppearanceSettings copyWith({
    LoafThemeId? theme,
    bool? externalMedia,
    bool? reduceMotion,
  }) => AppearanceSettings(
    theme: theme ?? this.theme,
    externalMedia: externalMedia ?? this.externalMedia,
    reduceMotion: reduceMotion ?? this.reduceMotion,
  );

  @override
  Map<String, Object> toJson() => {
    'theme': theme.name,
    'externalMedia': externalMedia,
    'reduceMotion': ?reduceMotion,
  };
}

class AppearanceController extends ChangeNotifier {
  AppearanceController({
    required this._store,
    this._settings = const AppearanceSettings(),
    this._reduceMotionByDefault = false,
  }) {
    externalMediaListenable = ValueNotifier(_settings.externalMedia);
  }

  static Future<AppearanceController> load(
    Store<AppearanceSettings> store, {
    bool reduceMotionByDefault = false,
  }) async => AppearanceController(
    store: store,
    settings: await store.load() ?? const AppearanceSettings(),
    reduceMotionByDefault: reduceMotionByDefault,
  );

  final Store<AppearanceSettings> _store;
  final bool _reduceMotionByDefault;
  AppearanceSettings _settings;

  LoafThemeId get chosen => _settings.theme;
  bool get externalMedia => _settings.externalMedia;
  bool get reduceMotion => _settings.reduceMotion ?? _reduceMotionByDefault;

  /// [externalMedia] for the Matrix side, which reads it without knowing
  /// about themes.
  late final ValueNotifier<bool> externalMediaListenable;

  void choose(LoafThemeId theme) => _update(_settings.copyWith(theme: theme));

  void setExternalMedia(bool on) =>
      _update(_settings.copyWith(externalMedia: on));

  void setReduceMotion(bool on) =>
      _update(_settings.copyWith(reduceMotion: on));

  void _update(AppearanceSettings next) {
    if (next.theme == chosen &&
        next.externalMedia == externalMedia &&
        next.reduceMotion == _settings.reduceMotion) {
      return;
    }
    _settings = next;
    externalMediaListenable.value = next.externalMedia;
    notifyListeners();
    // A pick that can't be saved still applies for this run; losing it at
    // the next launch beats crashing over a theme.
    _store.save(next).then((_) {}, onError: (Object _) {});
  }

  @override
  void dispose() {
    externalMediaListenable.dispose();
    super.dispose();
  }
}

/// Sits above `MaterialApp`, so routes on the root navigator — the settings
/// dialog among them — can reach the controller.
class AppearanceScope extends InheritedNotifier<AppearanceController> {
  const AppearanceScope({
    super.key,
    required AppearanceController controller,
    required super.child,
  }) : super(notifier: controller);

  static AppearanceController? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<AppearanceScope>()?.notifier;
}
