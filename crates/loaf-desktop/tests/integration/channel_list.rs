//! After sign-in: the first sync, then the rail, the channel column and the
//! profile card, following what the account's sync brings in.

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::test_support::{RoomListAnswer, SyncedRoom};
use loaf_desktop::Bridge;

use crate::support::{Homeserver, Ports, click, is_shown, open_app, sign_in, wait_for, wait_until};

/// A room outside every space, named `name`.
fn room(name: &str) -> SyncedRoom {
    SyncedRoom::room(&format!("!{name}:example.org"), name)
}

#[gpui::test]
fn a_list_model_follows_its_list(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let two = [room("kitchen"), room("books")];
    let (server, answer) = ports.block_on(async {
        let server = Homeserver::new().await;
        let answer = server.mount_synced_account(&two, 2).await;
        (server, answer)
    });
    let cx = open_app(cx, &ports, server.address());
    let account = sign_in(cx, &ports, &server);

    let model = cx.update(|_, cx| Bridge::list_model(account.rooms().home_rooms(), cx));
    wait_until(cx, |cx| model.read_with(cx, |model, _| model.rows().len()) == 2);
    answer.set(&[room("kitchen"), room("books"), room("garden")], 3);
    wait_until(cx, |cx| model.read_with(cx, |model, _| model.rows().len()) == 3);
}

/// The server name of the account the mock homeserver signs in.
const SERVER: &str = "example.org";

/// The first sync's heading.
const RISING: &str = "heading Your loaf is rising";

/// Three rooms outside every space.
fn three_rooms() -> [SyncedRoom; 3] {
    [room("kitchen"), room("books"), room("garden")]
}

/// A server that syncs `rooms` of `total`, with the app open on it.
fn open_on_synced_server<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    rooms: &[SyncedRoom],
    total: u32,
) -> (&'app mut VisualTestContext, Homeserver, RoomListAnswer) {
    let (server, answer) = ports.block_on(async {
        let server = Homeserver::new().await;
        let answer = server.mount_synced_account(rooms, total).await;
        (server, answer)
    });
    let cx = open_app(cx, ports, server.address());
    (cx, server, answer)
}

#[gpui::test]
fn signing_in_shows_the_first_sync_page(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms, 3);
    let held = ports.block_on(server.hold_room_list(&rooms, 3));
    sign_in(cx, &ports, &server);

    wait_for(cx, RISING);
    assert!(is_shown(cx, &format!("text connecting to {SERVER}")));
    assert!(is_shown(cx, "progress 0"));
    assert!(is_shown(cx, "button sign out"));
    assert!(is_shown(cx, "title-bar-row"));
    held.release();
}

#[gpui::test]
fn the_count_follows_the_rooms(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);

    wait_for(cx, "text 1 of 3 rooms");
    assert!(is_shown(cx, "progress 33"));
    answer.set(&rooms, 3);
    wait_for(cx, "space-rail");
    assert!(!is_shown(cx, RISING));
}

#[gpui::test]
fn a_server_that_drops_shows_the_warning_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, "text 1 of 3 rooms");

    let banner = format!("banner: can't reach {SERVER} Trying again.");
    let outage = ports.block_on(server.take_down());
    wait_for(cx, &banner);
    assert!(is_shown(cx, "progress 33"));
    assert!(is_shown(cx, "text 1 of 3 rooms"));
    drop(outage);
    wait_until(cx, |cx| !is_shown(cx, &banner));
    assert!(is_shown(cx, "progress 33"));
}

#[gpui::test]
fn an_unsupported_server_says_which_feature(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server.mount_password_login("alice", "pw").await;
        server.mount_logout().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    sign_in(cx, &ports, &server);

    wait_for(
        cx,
        &format!("error: can't sync with {SERVER} {SERVER} doesn't support Simplified Sliding Sync (MSC4186)."),
    );
    assert!(is_shown(cx, "button sign out"));
    assert!(!is_shown(cx, RISING));
    assert!(!is_shown(cx, "progress 0"));
}

#[gpui::test]
fn sign_out_on_the_first_sync_page_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, "text 1 of 3 rooms");

    click(cx, "button sign out");
    wait_for(cx, "button use a password");
    assert!(!is_shown(cx, RISING));
}

#[gpui::test]
fn a_stored_session_that_synced_opens_the_shell_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&three_rooms(), 3).await;
        server
    });
    ports.store_synced_session(&server);

    let cx = open_app(cx, &ports, server.address());
    assert!(is_shown(cx, "space-rail"));
    assert!(!is_shown(cx, RISING));
}
