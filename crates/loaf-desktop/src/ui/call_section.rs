//! The design system's Call section: the call the person is in, as the top
//! row of the profile card.

use crate::ui::icon::IconName;
use gpui::{
    App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;

use crate::messages;
use crate::ui::icon_button::{IconButton, IconVariant, Size};
use crate::ui::loading_loaf::LoadingLoaf;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{ICON_SM, SPACE_1, SPACE_2, SPACE_3, Scheme};

/// The air between the name and the lock after it.
const LOCK_GAP: Pixels = px(6.0);

/// The least height of the channel's row: `control-sm` under its
/// `space-2` of padding.
const CHANNEL_ROW: Pixels = px(40.0);

/// How far along the call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStage {
    /// Being joined.
    Joining,
    /// Joined.
    Joined,
}

/// What pressing a control runs.
pub type OnPress = Box<dyn Fn(&mut Window, &mut App)>;

/// How the microphone stands, as the mute control shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneControl {
    /// Sent: the control mutes it.
    Live,
    /// Muted: the control unmutes it.
    Muted,
    /// It can't be used: the control is disabled.
    Unusable,
}

/// How the camera stands, as the camera control shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraControl {
    /// Off: the control turns it on.
    Off,
    /// Being started, waiting on the operating system or the camera: the
    /// control is disabled.
    Starting,
    /// On: the control turns it off.
    On,
}

/// How the screen share stands, as the share control shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareControl {
    /// Nothing is shared: the control shares the screen.
    Off,
    /// The person is picking what to share: the control is disabled.
    Starting,
    /// Shared: the control opens the share settings panel.
    Sharing,
    /// This system's screen can't be shared: the control is disabled, its
    /// tooltip saying why.
    Unavailable {
        /// Why, as the tooltip says it.
        why: SharedString,
    },
}

/// How the call settings panel stands, as the call settings control shows
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsControl {
    /// The panel is closed: the control opens it.
    #[default]
    PanelClosed,
    /// The panel is open: the control rests on its fill and closes it.
    PanelOpen,
}

/// The call's five controls: mute, camera, share, call settings and leave.
/// They spread evenly across the width they are given.
#[derive(IntoElement)]
pub struct CallControls {
    /// How the microphone stands.
    microphone: MicrophoneControl,
    /// How the camera stands.
    camera: CameraControl,
    /// How the screen share stands.
    share: ShareControl,
    /// How the call settings panel stands.
    settings: SettingsControl,
    /// What mutes or unmutes.
    on_mute: Option<OnPress>,
    /// What turns the camera on or off.
    on_camera: Option<OnPress>,
    /// What shares the screen, or opens the share settings panel while it
    /// is shared.
    on_share: Option<OnPress>,
    /// What opens or closes the call settings panel.
    on_settings: Option<OnPress>,
    /// What leaves the call.
    on_leave: Option<OnPress>,
}

impl CallControls {
    /// The controls of a call whose microphone, camera and screen share
    /// stand as `microphone`, `camera` and `share` say, with the call
    /// settings panel closed.
    #[must_use]
    pub const fn new(microphone: MicrophoneControl, camera: CameraControl, share: ShareControl) -> Self {
        Self {
            microphone,
            camera,
            share,
            settings: SettingsControl::PanelClosed,
            on_mute: None,
            on_camera: None,
            on_share: None,
            on_settings: None,
            on_leave: None,
        }
    }

    /// Shows the call settings control as `settings` says the panel stands.
    #[must_use]
    pub const fn settings(mut self, settings: SettingsControl) -> Self {
        self.settings = settings;
        self
    }

    /// Runs `handler` when the mute control is pressed.
    #[must_use]
    pub fn on_mute(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_mute = Some(Box::new(handler));
        self
    }

    /// Runs `handler` when the camera control is pressed.
    #[must_use]
    pub fn on_camera(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_camera = Some(Box::new(handler));
        self
    }

    /// Runs `handler` when the share control is pressed.
    #[must_use]
    pub fn on_share(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_share = Some(Box::new(handler));
        self
    }

    /// Runs `handler` when the call settings control is pressed.
    #[must_use]
    pub fn on_settings(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_settings = Some(Box::new(handler));
        self
    }

    /// Runs `handler` when the leave control is pressed.
    #[must_use]
    pub fn on_leave(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_leave = Some(Box::new(handler));
        self
    }

    /// The mute control.
    fn draw_mute(microphone: MicrophoneControl, mute: Option<OnPress>) -> IconButton {
        let control = match microphone {
            MicrophoneControl::Live => IconButton::new("mute", IconName::Mic, messages::MUTE),
            MicrophoneControl::Muted => IconButton::new("mute", IconName::MicOff, messages::UNMUTE)
                .variant(IconVariant::Danger)
                .active(true),
            MicrophoneControl::Unusable => IconButton::new("mute", IconName::MicOff, messages::MUTE).disabled(true),
        };
        control.size(Size::Sm).on_click(move |_, window, cx| {
            if let Some(mute) = &mute {
                mute(window, cx);
            }
        })
    }

    /// The camera control.
    fn draw_camera(camera: CameraControl, turn_camera: Option<OnPress>) -> IconButton {
        let control = match camera {
            CameraControl::Off => IconButton::new("camera", IconName::VideoOff, messages::TURN_CAMERA_ON),
            CameraControl::On => IconButton::new("camera", IconName::Video, messages::TURN_CAMERA_OFF).active(true),
            CameraControl::Starting => {
                IconButton::new("camera", IconName::Video, messages::TURN_CAMERA_OFF).disabled(true)
            }
        };
        control.size(Size::Sm).on_click(move |_, window, cx| {
            if let Some(turn_camera) = &turn_camera {
                turn_camera(window, cx);
            }
        })
    }

    /// The share control.
    fn draw_share(share: ShareControl, press: Option<OnPress>) -> IconButton {
        let label = match share {
            ShareControl::Sharing => messages::SHARE_SETTINGS,
            ShareControl::Off | ShareControl::Starting | ShareControl::Unavailable { why: _ } => messages::SHARE_SCREEN,
        };
        let control = IconButton::new("share", IconName::MonitorUp, label);
        let control = match share {
            ShareControl::Off => control,
            ShareControl::Starting => control.disabled(true),
            ShareControl::Sharing => control.active(true),
            ShareControl::Unavailable { why } => control.disabled(true).tooltip(why),
        };
        control.size(Size::Sm).on_click(move |_, window, cx| {
            if let Some(press) = &press {
                press(window, cx);
            }
        })
    }
}

impl RenderOnce for CallControls {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (on_settings, leave) = (self.on_settings, self.on_leave);
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(Self::draw_mute(self.microphone, self.on_mute))
            .child(Self::draw_camera(self.camera, self.on_camera))
            .child(Self::draw_share(self.share, self.on_share))
            .child(
                IconButton::new("call settings", IconName::SlidersHorizontal, messages::CALL_SETTINGS)
                    .size(Size::Sm)
                    .active(self.settings == SettingsControl::PanelOpen)
                    .on_click(move |_, window, cx| {
                        if let Some(open_settings) = &on_settings {
                            open_settings(window, cx);
                        }
                    }),
            )
            .child(
                IconButton::new("leave call", IconName::PhoneOff, messages::LEAVE_CALL)
                    .variant(IconVariant::Danger)
                    .size(Size::Sm)
                    .on_click(move |_, window, cx| {
                        if let Some(leave) = &leave {
                            leave(window, cx);
                        }
                    }),
            )
    }
}

/// The call's two rows: the channel's name with how far along the call
/// is, over its controls.
#[derive(IntoElement)]
pub struct CallSection {
    /// The voice channel's name.
    channel: SharedString,
    /// How far along the call is.
    stage: CallStage,
    /// Whether the call is encrypted.
    encrypted: bool,
    /// The controls under the channel.
    controls: CallControls,
}

impl CallSection {
    /// The unencrypted call of the voice channel `channel`, at `stage`,
    /// with `controls` under it.
    pub fn new(channel: impl Into<SharedString>, stage: CallStage, controls: CallControls) -> Self {
        Self {
            channel: channel.into(),
            stage,
            encrypted: false,
            controls,
        }
    }

    /// Shows the lock when the call is `encrypted`.
    #[must_use]
    pub const fn encrypted(mut self, encrypted: bool) -> Self {
        self.encrypted = encrypted;
        self
    }
}

impl RenderOnce for CallSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let label = format!("call-section {}", self.channel);
        let joining = self.stage == CallStage::Joining;
        let lead = match self.stage {
            CallStage::Joining => LoadingLoaf::new("joining").icon().into_any_element(),
            CallStage::Joined => draw_icon(IconName::Volume2, "call-section speaker", scheme.ink).into_any_element(),
        };
        let name = Text::new(TextStyle::TitleSm, self.channel).tone(if joining { Tone::Muted } else { Tone::Ink });
        let channel = div()
            .w_full()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .min_h(CHANNEL_ROW)
            .pt(SPACE_2)
            .px(SPACE_3)
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(LOCK_GAP)
                            .min_w_0()
                            .child(div().min_w_0().truncate().child(name))
                            .when(self.encrypted, |line| {
                                line.child(draw_icon(IconName::Lock, "call-section lock", scheme.ink_muted))
                            }),
                    )
                    .when(joining, |words| {
                        words.child(Text::new(TextStyle::Caption, messages::JOINING).tone(Tone::Muted))
                    }),
            );
        div()
            .debug_selector(move || label)
            .w_full()
            .flex()
            .flex_col()
            .child(channel)
            .child(
                div()
                    .debug_selector(|| "call-section controls".to_owned())
                    .w_full()
                    .pt(SPACE_1)
                    .px(SPACE_2)
                    .pb(SPACE_2)
                    .child(self.controls),
            )
    }
}

/// `icon` at `icon-sm` in `ink`, which keeps its width; tests find it by
/// `name`.
fn draw_icon(icon: IconName, name: &'static str, ink: Hsla) -> impl IntoElement {
    div()
        .debug_selector(move || name.to_owned())
        .flex_none()
        .size(ICON_SM)
        .child(Icon::new(icon).size(ICON_SM).text_color(ink))
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use gpui_component::Colorize as _;

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::theme::Theme;

    /// How many times each control was pressed.
    #[derive(Default)]
    struct Presses {
        /// Mute.
        mute: Cell<u32>,
        /// Camera.
        camera: Cell<u32>,
        /// Share.
        share: Cell<u32>,
        /// Call settings.
        settings: Cell<u32>,
        /// Leave.
        leave: Cell<u32>,
    }

    /// Counts a press in what `count` picks of `presses`.
    fn counting(presses: &Rc<Presses>, count: fn(&Presses) -> &Cell<u32>) -> impl Fn(&mut Window, &mut App) + 'static {
        let presses = Rc::clone(presses);
        move |_, _| {
            let presses = count(&presses);
            presses.set(presses.get().saturating_add(1));
        }
    }

    /// A call section as wide as the profile card, counting presses.
    struct Section {
        /// The channel's name.
        channel: &'static str,
        /// How far along the call is.
        stage: CallStage,
        /// Whether it is encrypted.
        encrypted: bool,
        /// How the microphone stands.
        microphone: MicrophoneControl,
        /// How the camera stands.
        camera: CameraControl,
        /// How the screen share stands.
        share: ShareControl,
        /// How the call settings panel stands.
        settings: SettingsControl,
        /// How many times each control was pressed.
        presses: Rc<Presses>,
    }

    impl Render for Section {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let controls = CallControls::new(self.microphone, self.camera, self.share.clone())
                .settings(self.settings)
                .on_mute(counting(&self.presses, |presses| &presses.mute))
                .on_camera(counting(&self.presses, |presses| &presses.camera))
                .on_share(counting(&self.presses, |presses| &presses.share))
                .on_settings(counting(&self.presses, |presses| &presses.settings))
                .on_leave(counting(&self.presses, |presses| &presses.leave));
            div()
                .w(px(306.0))
                .child(CallSection::new(self.channel, self.stage, controls).encrypted(self.encrypted))
        }
    }

    /// Opens `section`, and returns its count of presses.
    fn open_section(cx: &mut TestAppContext, section: Section) -> (Rc<Presses>, &mut VisualTestContext) {
        let presses = Rc::clone(&section.presses);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| section);
        cx.run_until_parked();
        (presses, cx)
    }

    /// The section of `channel` at `stage` with a live microphone.
    fn section(channel: &'static str, stage: CallStage, encrypted: bool) -> Section {
        Section {
            channel,
            stage,
            encrypted,
            microphone: MicrophoneControl::Live,
            camera: CameraControl::Off,
            share: ShareControl::Off,
            settings: SettingsControl::PanelClosed,
            presses: Rc::default(),
        }
    }

    /// Opens the section of `channel` at `stage`, and returns its count of
    /// presses.
    fn open<'app>(
        cx: &'app mut TestAppContext,
        channel: &'static str,
        stage: CallStage,
        encrypted: bool,
    ) -> (Rc<Presses>, &'app mut VisualTestContext) {
        open_section(cx, section(channel, stage, encrypted))
    }

    /// Whether an element carries `selector`.
    fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
        cx.debug_bounds(Box::leak(selector.into_boxed_str())).is_some()
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_five_controls_spread_evenly_under_the_channel_in_order(cx: &mut TestAppContext) {
        for stage in [CallStage::Joining, CallStage::Joined] {
            let (_, cx) = open(cx, "hangout", stage, false);
            let section = bounds(cx, "call-section hangout");
            let controls = [
                bounds(cx, "icon-button mute"),
                bounds(cx, "icon-button turn camera on"),
                bounds(cx, "icon-button share screen"),
                bounds(cx, "icon-button call settings"),
                bounds(cx, "icon-button leave call"),
            ];
            let gap = controls[1].left() - controls[0].right();
            for pair in controls.windows(2) {
                assert_eq!(pair[1].left() - pair[0].right(), gap, "{stage:?}");
                assert_eq!(pair[0].size.width, px(32.0));
            }
            assert!(gap > px(0.0), "{stage:?}");
            assert_eq!(controls[0].left() - section.left(), SPACE_2, "{stage:?}");
            assert_eq!(section.right() - controls[4].right(), SPACE_2, "{stage:?}");
            assert_eq!(section.bottom() - controls[4].bottom(), SPACE_2, "{stage:?}");
            assert!(controls[0].top() >= bounds(cx, "text hangout").bottom(), "{stage:?}");
        }
    }

    #[gpui::test]
    fn a_screen_that_isnt_shared_is_shared_by_its_control(cx: &mut TestAppContext) {
        let (presses, cx) = open(cx, "hangout", CallStage::Joined, false);

        let point = bounds(cx, "icon-button share screen").center();
        cx.simulate_click(point, Modifiers::none());

        assert_eq!(presses.share.get(), 1);
    }

    #[gpui::test]
    fn a_shared_screen_reads_share_settings_on_its_held_fill(cx: &mut TestAppContext) {
        let sharing = Section {
            share: ShareControl::Sharing,
            ..section("hangout", CallStage::Joined, false)
        };
        let (presses, cx) = open_section(cx, sharing);

        let fill = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(cx, format!("icon-button share settings fill {fill} rise {fill}")));
        assert!(cx.debug_bounds("icon-button share screen").is_none());
        let point = bounds(cx, "icon-button share settings").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(presses.share.get(), 1);
    }

    #[gpui::test]
    fn a_share_that_is_starting_or_unavailable_cant_be_pressed(cx: &mut TestAppContext) {
        for share in [
            ShareControl::Starting,
            ShareControl::Unavailable {
                why: SharedString::from(messages::NO_GPU_EXPORT),
            },
        ] {
            let disabled = Section {
                share: share.clone(),
                ..section("hangout", CallStage::Joined, false)
            };
            let (presses, cx) = open_section(cx, disabled);

            let point = bounds(cx, "icon-button share screen").center();
            cx.simulate_click(point, Modifiers::none());

            assert_eq!(presses.share.get(), 0, "{share:?}");
        }
    }

    #[gpui::test]
    fn each_control_runs_its_own_action(cx: &mut TestAppContext) {
        let (presses, cx) = open(cx, "hangout", CallStage::Joined, false);
        let tally = |counts: &Presses| (counts.mute.get(), counts.settings.get(), counts.leave.get());

        let point = bounds(cx, "icon-button mute").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(tally(&presses), (1, 0, 0));
        let point = bounds(cx, "icon-button call settings").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(tally(&presses), (1, 1, 0));
        assert_eq!(presses.camera.get(), 0);
    }

    #[gpui::test]
    fn a_camera_that_is_off_is_turned_on_by_its_control(cx: &mut TestAppContext) {
        let (presses, cx) = open(cx, "hangout", CallStage::Joined, false);

        let clear = Hsla::transparent_black().to_hex();
        let rise = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(
            cx,
            format!("icon-button turn camera on fill {clear} rise {rise}")
        ));
        let point = bounds(cx, "icon-button turn camera on").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(presses.camera.get(), 1);
    }

    #[gpui::test]
    fn a_camera_that_is_on_reads_turn_off_on_its_held_fill(cx: &mut TestAppContext) {
        let on = Section {
            camera: CameraControl::On,
            ..section("hangout", CallStage::Joined, false)
        };
        let (presses, cx) = open_section(cx, on);

        let fill = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(
            cx,
            format!("icon-button turn camera off fill {fill} rise {fill}")
        ));
        assert!(cx.debug_bounds("icon-button turn camera on").is_none());
        let point = bounds(cx, "icon-button turn camera off").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(presses.camera.get(), 1);
    }

    #[gpui::test]
    fn a_camera_that_is_starting_cant_be_pressed(cx: &mut TestAppContext) {
        let starting = Section {
            camera: CameraControl::Starting,
            ..section("hangout", CallStage::Joined, false)
        };
        let (presses, cx) = open_section(cx, starting);

        let point = bounds(cx, "icon-button turn camera off").center();
        cx.simulate_click(point, Modifiers::none());

        assert_eq!(presses.camera.get(), 0);
    }

    #[gpui::test]
    fn a_muted_microphone_reads_unmute_on_a_held_danger_fill(cx: &mut TestAppContext) {
        let scheme = Theme::matcha().light;
        let muted = Section {
            microphone: MicrophoneControl::Muted,
            ..section("hangout", CallStage::Joined, false)
        };
        let (presses, cx) = open_section(cx, muted);

        let held = scheme.danger_soft.to_hex();
        assert!(shown(cx, format!("icon-button unmute fill {held} rise {held}")));
        assert!(cx.debug_bounds("icon-button mute").is_none());
        let point = bounds(cx, "icon-button unmute").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(presses.mute.get(), 1);
    }

    #[gpui::test]
    fn an_unusable_microphone_disables_mute(cx: &mut TestAppContext) {
        let unusable = Section {
            microphone: MicrophoneControl::Unusable,
            ..section("hangout", CallStage::Joined, false)
        };
        let (presses, cx) = open_section(cx, unusable);

        let clear = Hsla::transparent_black().to_hex();
        let rise = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(cx, format!("icon-button mute fill {clear} rise {rise}")));
        let point = bounds(cx, "icon-button mute").center();
        cx.simulate_click(point, Modifiers::none());
        assert_eq!(presses.mute.get(), 0);
    }

    #[gpui::test]
    fn the_settings_control_rests_on_its_fill_while_the_panel_is_open(cx: &mut TestAppContext) {
        let open_panel = Section {
            settings: SettingsControl::PanelOpen,
            ..section("hangout", CallStage::Joined, false)
        };
        let (_, cx) = open_section(cx, open_panel);

        let fill = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(cx, format!("icon-button call settings fill {fill} rise {fill}")));
    }

    #[gpui::test]
    fn joining_draws_the_loaf_in_the_speakers_place(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joining, false);
        assert!(bounds(cx, "loading-loaf").right() < bounds(cx, "text hangout").left());
        assert!(cx.debug_bounds("call-section speaker").is_none());
        let (name, state) = (bounds(cx, "text hangout"), bounds(cx, "text joining"));
        assert_eq!(state.left(), name.left());
        assert!(state.top() >= name.bottom());
    }

    #[gpui::test]
    fn joined_draws_the_speaker_and_no_state(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joined, false);
        assert!(bounds(cx, "call-section speaker").right() < bounds(cx, "text hangout").left());
        assert!(cx.debug_bounds("loading-loaf").is_none());
        assert!(cx.debug_bounds("text joining").is_none());
        assert!(cx.debug_bounds("call-section lock").is_none());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_lock_sits_6px_after_the_name(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joined, true);
        let gap = bounds(cx, "call-section lock").left() - bounds(cx, "text hangout").right();
        assert_eq!(gap, px(6.0));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_long_name_never_pushes_out_the_lock(cx: &mut TestAppContext) {
        let name = "a-very-long-voice-channel-name-that-never-seems-to-end";
        let (_, cx) = open(cx, name, CallStage::Joined, true);
        let section = bounds(cx, &format!("call-section {name}"));
        let lock = bounds(cx, "call-section lock");
        assert_eq!(section.size.width, px(306.0));
        assert_eq!(lock.right() + SPACE_3, section.right());
    }

    #[gpui::test]
    fn leave_can_be_pressed_at_every_stage(cx: &mut TestAppContext) {
        for stage in [CallStage::Joining, CallStage::Joined] {
            let (presses, cx) = open(cx, "hangout", stage, false);
            let leave = bounds(cx, "icon-button leave call").center();
            cx.simulate_click(leave, Modifiers::none());
            assert_eq!(presses.leave.get(), 1, "{stage:?}");
        }
    }
}
