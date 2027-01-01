//! Video in a call: the camera control and why a camera didn't start, the
//! video grid that takes the people grid's place, a tile's popover, and
//! the camera in the call settings panel.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use gpui::{
    I420Planes, MouseButton, PaintSurface, SurfaceSource, TestAppContext, VideoRotation, VideoStream,
    VisualTestContext, YuvMatrix, YuvRange, px,
};
use loaf_core::calls::{Camera, CameraChoice, CameraError, Cameras, PictureId, PictureKind};
use loaf_core::fakes::CameraCall;
use loaf_core::ports::media_engine::{CameraUnsent, MediaEvent, MediaPicture};
use loaf_desktop::ui::video::VideoFeed;
use loaf_desktop::{PictureSubscription, messages};

#[cfg(target_os = "macos")]
use crate::support::button;
use crate::support::{
    Ports, banner, bounds, click, error_banner, icon_button, is_shown, list_row, person, text, wait_for, wait_until,
    wait_until_gone,
};
use crate::voice::{
    ADALIND_IDENTITY, ALICE_IDENTITY, ERROR_SHOWS, MYRA_IDENTITY, Voice, join_hangout, menu_row, open_call_settings,
    open_with_everyone, played, right_click, set_slider, sounding,
};

/// Signs in to an account whose hangout has Adalind, Myra and the account
/// itself in its call, joins it and waits for the people in the pane.
fn open_in_call<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, Voice) {
    let (cx, voice) = open_with_everyone(cx, ports);
    join_hangout(cx, ports, &voice);
    wait_for(cx, &person("Alice"));
    (cx, voice)
}

/// The picture numbered `id` that the device `identity` sends.
fn picture(identity: &str, kind: PictureKind, id: u64) -> MediaPicture {
    MediaPicture {
        identity: identity.to_owned(),
        kind,
        id: PictureId::from(id),
    }
}

/// Has the call's backend carry `pictures` and no others.
fn send_pictures(ports: &Ports, pictures: Vec<MediaPicture>) {
    ports.media.emit("sfu.", MediaEvent::Pictures(pictures));
}

/// The debug label of the video tile of the picture numbered `id`.
fn tile(id: u64) -> String {
    format!("video tile {id}")
}

/// The debug label of the popover of the video tile of the picture
/// numbered `id`.
fn tile_popover(id: u64) -> String {
    format!("popover tile {id}")
}

/// Right-clicks the video tile of the picture numbered `id` and waits for
/// its popover. A popover is placed in the frame after the one that
/// measures its anchor, and the test window draws none on its own.
fn open_tile_popover(cx: &mut VisualTestContext, id: u64) {
    right_click(cx, &tile(id));
    cx.update(|window, _| window.refresh());
    wait_for(cx, &tile_popover(id));
}

/// The debug label of the chosen way a picture sits, which reads `option`.
fn chosen_fit(option: &str) -> String {
    format!("segmented {} {option} chosen", messages::PICTURE_FIT)
}

/// What the camera's control was asked of the first media connection.
fn camera_calls(ports: &Ports) -> Vec<CameraCall> {
    ports.media.connections()[0].camera_calls.clone()
}

/// Presses the camera control until the camera, which is on or starting,
/// is off again: the control does nothing while the camera starts.
fn turn_camera_off(cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        if is_shown(cx, &icon_button(messages::TURN_CAMERA_OFF)) {
            click(cx, &icon_button(messages::TURN_CAMERA_OFF));
        }
        is_shown(cx, &icon_button(messages::TURN_CAMERA_ON))
    });
}

#[gpui::test]
fn the_camera_control_turns_the_camera_on_and_off(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &icon_button(messages::TURN_CAMERA_OFF));
    assert_eq!(camera_calls(&ports), [CameraCall::Start]);

    turn_camera_off(cx);
    wait_until(cx, |_| camera_calls(&ports) == [CameraCall::Start, CameraCall::Stop]);
}

#[gpui::test]
fn a_refused_camera_shows_its_banner_until_the_camera_starts(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_camera(CameraError::AccessRefused);
    let (cx, _voice) = open_in_call(cx, &ports);
    let blocked = banner(messages::CAMERA_BLOCKED, messages::CAMERA_REFUSED);

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &blocked);
    assert!(
        is_shown(cx, &icon_button(messages::TURN_CAMERA_ON)),
        "the control is off again"
    );
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &blocked), "it stays while the camera is refused");

    #[cfg(target_os = "macos")]
    {
        click(cx, &button(messages::OPEN_SETTINGS));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Camera")
        );
    }

    ports.media.allow_camera();
    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_until_gone(cx, &blocked);
    wait_for(cx, &icon_button(messages::TURN_CAMERA_OFF));
}

#[gpui::test]
fn a_refused_cameras_banner_goes_with_the_call(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_camera(CameraError::AccessRefused);
    let (cx, _voice) = open_in_call(cx, &ports);
    let blocked = banner(messages::CAMERA_BLOCKED, messages::CAMERA_REFUSED);
    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &blocked);

    click(cx, &icon_button(messages::LEAVE_CALL));

    wait_until_gone(cx, &blocked);
}

#[gpui::test]
fn no_camera_shows_its_banner_for_five_seconds_each_time(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_camera(CameraError::NoCamera);
    let (cx, _voice) = open_in_call(cx, &ports);
    let none = banner(messages::NO_CAMERA, messages::NO_CAMERA_HERE);

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &none);
    assert!(
        is_shown(cx, &icon_button(messages::TURN_CAMERA_ON)),
        "the control is off again"
    );
    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &none));
    wait_until_gone(cx, &none);

    // The same failure again is said again.
    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &none);
}

/// The built-in camera's name.
const BUILT_IN: &str = "FaceTime HD Camera";

#[gpui::test]
fn a_camera_that_didnt_start_names_what_failed_for_five_seconds(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_camera(CameraError::InUse {
        camera: BUILT_IN.to_owned(),
    });
    let (cx, voice) = open_in_call(cx, &ports);
    let in_use = error_banner(
        messages::CAMERA_DIDNT_START,
        "FaceTime HD Camera is in use by another app.",
    );

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &in_use);
    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &in_use));
    wait_until_gone(cx, &in_use);

    // A camera the backend didn't take names the backend.
    ports.media.refuse_camera(CameraUnsent::NotTaken {
        message: "track limit reached".to_owned(),
    });
    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    let host = voice.sfu_host();
    wait_for(
        cx,
        &error_banner(
            messages::CAMERA_DIDNT_START,
            &format!("{host} didn't take the camera: track limit reached."),
        ),
    );
}

#[gpui::test]
fn a_camera_that_stops_in_a_call_says_why_and_is_off(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &icon_button(messages::TURN_CAMERA_OFF));

    let unplugged = CameraError::Disconnected {
        camera: BUILT_IN.to_owned(),
    };
    ports.media.emit("sfu.", MediaEvent::CameraNotSent(unplugged.into()));

    wait_for(
        cx,
        &error_banner(messages::CAMERA_DIDNT_START, "FaceTime HD Camera was disconnected."),
    );
    wait_for(cx, &icon_button(messages::TURN_CAMERA_ON));
}

#[gpui::test]
fn someone_on_video_turns_the_people_into_the_video_grid(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);

    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);

    wait_for(cx, &tile(1));
    assert!(!is_shown(cx, &person("Myra")), "the people grid is gone");
    assert!(is_shown(cx, "column Adalind") && is_shown(cx, "column Alice"));
    assert!(!is_shown(cx, "column Myra"), "Myra is a tile");
    assert!(bounds(cx, &tile(1)).right() < bounds(cx, "column Adalind").left());

    // With nobody on video the people are back.
    send_pictures(&ports, Vec::new());
    wait_for(cx, &person("Myra"));
    assert!(!is_shown(cx, &tile(1)));
}

#[gpui::test]
fn the_grid_shows_only_in_the_calls_own_channel(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_for(cx, &tile(1));

    click(cx, &icon_button(messages::LEAVE_CALL));

    wait_until_gone(cx, &tile(1));
}

/// A picture's subscription that keeps whether it is received.
#[derive(Default)]
struct Subscribed(AtomicBool);

impl PictureSubscription for Subscribed {
    fn set_received(&self, received: bool) {
        self.0.store(received, Ordering::SeqCst);
    }
}

impl Subscribed {
    /// Whether the picture is received.
    fn is_received(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A picture someone sends, as the engine carries it: its number and its
/// subscription.
fn subscribe(ports: &Ports) -> (u64, Arc<Subscribed>) {
    let subscribed = Arc::new(Subscribed::default());
    let subscription: Arc<dyn PictureSubscription> = Arc::<Subscribed>::clone(&subscribed);
    let (id, _, _) = ports.frames.add_received(subscription);
    (id.get(), subscribed)
}

#[gpui::test]
fn pictures_are_received_only_while_the_pane_draws_them(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let (myras, myra) = subscribe(&ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, myras)]);
    wait_for(cx, &tile(myras));
    assert!(myra.is_received());

    click(cx, &list_row("general"));
    wait_until_gone(cx, &tile(myras));
    assert!(!myra.is_received());

    // A picture that starts while another room is open isn't received.
    let (adalinds, adalind) = subscribe(&ports);
    send_pictures(
        &ports,
        vec![
            picture(MYRA_IDENTITY, PictureKind::Camera, myras),
            picture(ADALIND_IDENTITY, PictureKind::Camera, adalinds),
        ],
    );
    cx.run_until_parked();
    assert!(!myra.is_received() && !adalind.is_received());

    click(cx, &list_row("hangout"));
    wait_for(cx, &tile(adalinds));
    assert!(myra.is_received() && adalind.is_received());
}

/// A grey picture of four pixels.
struct Grey;

impl I420Planes for Grey {
    fn width(&self) -> u32 {
        2
    }

    fn height(&self) -> u32 {
        2
    }

    fn plane(&self, index: usize) -> (&[u8], u32) {
        if index == 0 { (&[128; 4], 2) } else { (&[128; 1], 1) }
    }
}

/// One frame of a grey picture.
fn frame() -> SurfaceSource {
    VideoStream::new()
        .frame(Arc::new(Grey), YuvMatrix::Bt709, YuvRange::Limited, VideoRotation::None)
        .unwrap()
        .into()
}

#[gpui::test]
fn a_tile_shows_the_avatar_until_its_picture_has_a_frame(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let feed = VideoFeed::new();
    let id = ports.frames.add_own(feed.clone());
    let avatar = format!("{} avatar", tile(id.get()));

    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, id.get())]);
    wait_for(cx, &avatar);
    assert!(!is_shown(cx, "video frame"));

    feed.show(frame());

    wait_for(cx, "video frame");
    assert!(!is_shown(cx, &avatar));
}

/// The pictures the window drew last.
fn painted(cx: &mut VisualTestContext) -> Vec<PaintSurface> {
    cx.update(|window, _| window.painted_surfaces())
}

#[gpui::test]
fn the_own_camera_is_mirrored_and_no_one_elses(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let (their_feed, own_feed) = (VideoFeed::new(), VideoFeed::new());
    let theirs = ports.frames.add_own(their_feed.clone());
    let own = ports.frames.add_own(own_feed.clone());
    their_feed.show(frame());
    own_feed.show(frame());

    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, theirs.get())]);
    wait_for(cx, "video frame");
    assert_eq!(
        painted(cx).iter().map(|picture| picture.mirrored).collect::<Vec<_>>(),
        [false]
    );

    send_pictures(&ports, vec![picture(ALICE_IDENTITY, PictureKind::Camera, own.get())]);
    wait_for(cx, &tile(own.get()));
    wait_until(cx, |cx| {
        painted(cx).iter().map(|picture| picture.mirrored).collect::<Vec<_>>() == [true]
    });
}

#[gpui::test]
fn a_picture_told_to_fit_shows_whole_in_its_tile(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let feed = VideoFeed::new();
    let id = ports.frames.add_own(feed.clone());
    // A square picture in a wide tile.
    feed.show(frame());
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, id.get())]);
    wait_for(cx, "video frame");
    let filled = painted(cx).remove(0);
    assert!(
        filled.picture_bounds.size.height > filled.bounds.size.height,
        "it covers the tile, cut at the top and bottom: {filled:?}"
    );

    open_tile_popover(cx, id.get());
    click(cx, &format!("segmented {} {}", messages::PICTURE_FIT, messages::FIT));

    wait_until(cx, |cx| {
        let fitted = painted(cx).remove(0);
        fitted.picture_bounds.size.width < filled.bounds.size.width && fitted.picture_bounds == fitted.bounds
    });
}

#[gpui::test]
fn a_tile_shows_who_speaks_and_who_is_muted(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_for(cx, &tile(1));
    assert!(!is_shown(cx, &format!("{} ring", tile(1))));

    ports.media.emit(
        "sfu.",
        MediaEvent::Voices(vec![sounding(MYRA_IDENTITY, Some(40), false)]),
    );
    wait_for(cx, &format!("{} ring", tile(1)));

    ports
        .media
        .emit("sfu.", MediaEvent::Voices(vec![sounding(MYRA_IDENTITY, None, true)]));
    wait_for(cx, &format!("{} muted", tile(1)));
    assert!(!is_shown(cx, &format!("{} ring", tile(1))));
}

#[gpui::test]
fn a_screen_share_takes_the_stage_and_the_newest_wins(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let shared = vec![
        picture(MYRA_IDENTITY, PictureKind::Screen { paused: false }, 5),
        picture(ADALIND_IDENTITY, PictureKind::Camera, 6),
    ];

    send_pictures(&ports, shared.clone());

    wait_for(cx, &format!("{} screen", tile(5)));
    // Everyone is in the column, the sharer first; Adalind's camera is a
    // small tile there.
    let top_of = |cx: &mut VisualTestContext, name: &str| bounds(cx, &format!("column {name}")).top();
    assert!(top_of(cx, "Myra") < top_of(cx, "Adalind") && top_of(cx, "Adalind") < top_of(cx, "Alice"));
    assert!(bounds(cx, &tile(6)).size.width <= px(88.0));
    assert!(bounds(cx, &tile(5)).right() < bounds(cx, "column Myra").left());

    let both = shared
        .into_iter()
        .chain([picture(ADALIND_IDENTITY, PictureKind::Screen { paused: false }, 7)])
        .collect();
    send_pictures(&ports, both);

    wait_for(cx, &format!("{} screen", tile(7)));
    assert!(!is_shown(cx, &tile(5)), "the older share leaves the stage");
    assert!(top_of(cx, "Adalind") < top_of(cx, "Myra"));
}

#[gpui::test]
fn a_share_that_isnt_drawn_isnt_received(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let (older, older_share) = subscribe(&ports);
    let (camera, adalinds_camera) = subscribe(&ports);
    let (newer, newer_share) = subscribe(&ports);

    send_pictures(
        &ports,
        vec![
            picture(MYRA_IDENTITY, PictureKind::Screen { paused: false }, older),
            picture(ADALIND_IDENTITY, PictureKind::Camera, camera),
            picture(ADALIND_IDENTITY, PictureKind::Screen { paused: false }, newer),
        ],
    );

    wait_for(cx, &format!("{} screen", tile(newer)));
    wait_until(cx, |_| newer_share.is_received());
    assert!(adalinds_camera.is_received());
    assert!(!older_share.is_received());
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_right_click_on_someones_tile_opens_their_volume_and_how_the_picture_sits(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_for(cx, &tile(1));
    let pointer = bounds(cx, &tile(1)).center();

    open_tile_popover(cx, 1);

    // It rises into place under the pointer.
    wait_until(cx, |cx| bounds(cx, &tile_popover(1)).top() == pointer.y + px(8.0));
    let popover = bounds(cx, &tile_popover(1));
    assert_eq!((popover.left(), popover.size.width), (pointer.x, px(240.0)));

    set_slider(cx, &messages::volume_of("Myra"), 0.25);
    wait_until(cx, |_| {
        played(&ports, MYRA_IDENTITY).is_some_and(|percent| (49..=51).contains(&percent))
    });

    // A camera covers its tile until told to show whole, and stays so.
    assert!(is_shown(cx, &chosen_fit(messages::FILL)));
    click(cx, &format!("segmented {} {}", messages::PICTURE_FIT, messages::FIT));
    wait_for(cx, &chosen_fit(messages::FIT));
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, &tile_popover(1));
    open_tile_popover(cx, 1);
    assert!(is_shown(cx, &chosen_fit(messages::FIT)));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_right_click_on_someone_with_no_picture_opens_their_volume_at_the_pointer(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_for(cx, "column Adalind");
    let pointer = bounds(cx, "column Adalind").center();
    let volume = "popover volume of @adalind:example.org";

    right_click(cx, "column Adalind");
    cx.update(|window, _| window.refresh());

    wait_for(cx, volume);
    wait_until(cx, |cx| bounds(cx, volume).top() == pointer.y + px(8.0));
    set_slider(cx, &messages::volume_of("Adalind"), 0.25);
    wait_until(cx, |_| {
        played(&ports, ADALIND_IDENTITY).is_some_and(|percent| (49..=51).contains(&percent))
    });

    // The account has no volume of its own.
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, volume);
    right_click(cx, "column Alice");
    cx.update(|window, _| window.refresh());
    assert!(!is_shown(cx, "popover volume of @alice:example.org"));

    // With the last picture gone the people have the pane again.
    right_click(cx, "column Adalind");
    cx.update(|window, _| window.refresh());
    wait_for(cx, volume);
    send_pictures(&ports, Vec::new());
    wait_until_gone(cx, volume);
}

#[gpui::test]
fn someone_elses_paused_share_stays_on_the_stage_marked_paused(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(
        &ports,
        vec![picture(MYRA_IDENTITY, PictureKind::Screen { paused: false }, 5)],
    );
    wait_for(cx, &tile(5));
    let note = format!("{} note {}", tile(5), messages::PAUSED);
    assert!(!is_shown(cx, &note));

    send_pictures(
        &ports,
        vec![picture(MYRA_IDENTITY, PictureKind::Screen { paused: true }, 5)],
    );

    wait_for(cx, &note);
    send_pictures(
        &ports,
        vec![picture(MYRA_IDENTITY, PictureKind::Screen { paused: false }, 5)],
    );
    wait_until_gone(cx, &note);
    assert!(is_shown(cx, &tile(5)));
}

#[gpui::test]
fn a_shares_popover_sets_the_shares_own_sound(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(
        &ports,
        vec![picture(MYRA_IDENTITY, PictureKind::Screen { paused: false }, 5)],
    );
    wait_for(cx, &tile(5));
    let share_played = |ports: &Ports| {
        let volumes = ports.media.connections()[0].share_volumes.clone();
        let share = volumes.iter().find(|(identity, _)| identity == MYRA_IDENTITY)?;
        Some(share.1.percent())
    };

    open_tile_popover(cx, 5);

    assert!(is_shown(cx, &text(&messages::screen_of("Myra"))));
    assert!(is_shown(cx, &chosen_fit(messages::FIT)), "a share shows whole");
    set_slider(cx, &messages::share_volume_of("Myra"), 0.25);
    wait_until(cx, |_| {
        share_played(&ports).is_some_and(|percent| (49..=51).contains(&percent))
    });
    assert_eq!(
        played(&ports, MYRA_IDENTITY),
        Some(100),
        "Myra's own volume is unchanged"
    );

    // The level is still there when the popover opens again.
    let value = format!("slider {} value", messages::share_volume_of("Myra"));
    let shown = bounds(cx, &value);
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, &tile_popover(5));
    open_tile_popover(cx, 5);
    wait_until(cx, |cx| bounds(cx, &value).size == shown.size);
    let thumb = format!("slider {} thumb", messages::share_volume_of("Myra"));
    let track = bounds(cx, &format!("slider {} track", messages::share_volume_of("Myra")));
    assert!(
        bounds(cx, &thumb).center().x < track.center().x,
        "below the notch at 100%"
    );
}

#[gpui::test]
fn the_own_tiles_popover_holds_only_how_the_picture_sits(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(ALICE_IDENTITY, PictureKind::Camera, 2)]);
    wait_for(cx, &tile(2));

    open_tile_popover(cx, 2);

    assert!(is_shown(cx, &chosen_fit(messages::FILL)));
    assert!(!is_shown(cx, &format!("slider {} track", messages::volume_of("Alice"))));
}

#[gpui::test]
fn a_tiles_popover_closes_when_its_picture_ends_or_a_click_lands_outside(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    let both = vec![
        picture(MYRA_IDENTITY, PictureKind::Camera, 1),
        picture(ADALIND_IDENTITY, PictureKind::Camera, 2),
    ];
    send_pictures(&ports, both);
    wait_for(cx, &tile(1));
    open_tile_popover(cx, 1);

    // Another tile's popover takes its place.
    open_tile_popover(cx, 2);
    assert!(!is_shown(cx, &tile_popover(1)));

    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_until_gone(cx, &tile_popover(2));

    open_tile_popover(cx, 1);
    let outside = bounds(cx, "column Adalind").center();
    cx.simulate_mouse_down(outside, MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_up(outside, MouseButton::Left, gpui::Modifiers::none());
    wait_until_gone(cx, &tile_popover(1));
}

#[gpui::test]
fn a_tiles_popover_and_the_call_settings_panel_take_each_others_place(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    send_pictures(&ports, vec![picture(MYRA_IDENTITY, PictureKind::Camera, 1)]);
    wait_for(cx, &tile(1));
    open_call_settings(cx);

    open_tile_popover(cx, 1);
    wait_until_gone(cx, "popover call settings");

    open_call_settings(cx);
    wait_until_gone(cx, &tile_popover(1));
}

/// The camera named `name`.
fn camera(name: &str) -> Camera {
    Camera::new(name, name)
}

#[gpui::test]
fn the_panel_lists_the_cameras_and_films_with_the_chosen_one(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.set_cameras(Cameras::new(
        vec![camera(BUILT_IN), camera("Studio Display Camera")],
        Some(BUILT_IN.into()),
    ));
    let (cx, _voice) = open_in_call(cx, &ports);

    open_call_settings(cx);
    assert!(is_shown(cx, &text(messages::CAMERA)));
    let default = messages::system_default(Some("FaceTime HD Camera"));
    assert!(is_shown(cx, &format!("select camera reads {default}")));

    click(cx, "select camera");
    wait_for(cx, &menu_row("Studio Display Camera"));
    assert!(is_shown(cx, &format!("{} chosen", menu_row(&default))));
    click(cx, &menu_row("Studio Display Camera"));

    let studio = CameraChoice::Camera("Studio Display Camera".into());
    wait_until(cx, |_| ports.media.chosen_camera() == studio);
    wait_for(cx, "select camera reads Studio Display Camera");
    assert!(is_shown(cx, "popover call settings"), "choosing leaves the panel open");
}

#[gpui::test]
fn with_no_camera_the_picker_says_so_and_opens_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);

    open_call_settings(cx);

    assert!(is_shown(
        cx,
        &format!("select camera reads {}", messages::NO_CAMERA_DEVICE)
    ));
    click(cx, "select camera");
    cx.run_until_parked();
    assert!(!is_shown(cx, "popover camera"));
}
