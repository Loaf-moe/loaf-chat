//! Voice channels in a build that carries no calls, as Windows's is for
//! now: a call room is listed, and opening it shows its pane with a line
//! that says calls aren't there, and joins nothing.

use gpui::TestAppContext;
use loaf_core::test_support::{CallDevice, SyncedRoom, mount_call_backend, mount_hierarchy, start_token_service};
use loaf_desktop::messages;

use crate::support::{
    Homeserver, Ports, click, is_shown, list_row, open_app, pane_header, person, sign_in, text, wait_for,
};

/// The space the voice channel is in.
const LOAF: &str = "!loaf:example.org";
/// The voice channel in Loaf.
const HANGOUT: &str = "!hangout:example.org";

#[gpui::test]
fn picking_a_voice_channel_says_calls_arent_here_and_joins_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let tokens = ports.block_on(start_token_service());
    let hangout = SyncedRoom::voice(HANGOUT, "hangout")
        .with_members(&[("@adalind:example.org", "Adalind")])
        .in_call_on(
            &tokens.url(),
            &[CallDevice::joined_ago("@adalind:example.org", "DEVICE", 1_000)],
        );
    let rooms = vec![SyncedRoom::space(LOAF, "Loaf").with_children(&[HANGOUT]), hangout];
    // The homeserver and what was asked of its call backend, held to the end.
    let (server, calls) = ports.block_on(async {
        let server = Homeserver::new().await;
        let total = u32::try_from(rooms.len()).unwrap();
        server.mount_synced_account(&rooms, total).await;
        mount_hierarchy(&server.mock, LOAF, &[SyncedRoom::voice(HANGOUT, "hangout")]).await;
        server.mount_display_name("Alice").await;
        let calls = mount_call_backend(&server.mock, &tokens.url()).await;
        (server, calls)
    });
    let cx = open_app(cx, &ports, server.address());
    sign_in(cx, &ports, &server);
    wait_for(cx, "rail-item Loaf");
    click(cx, "rail-item Loaf");
    wait_for(cx, &list_row("hangout"));

    click(cx, &list_row("hangout"));
    wait_for(cx, &person("Adalind"));
    assert!(is_shown(cx, &pane_header("hangout")));
    assert!(is_shown(cx, &text(messages::CALLS_NOT_ON_WINDOWS)));
    cx.run_until_parked();
    assert_eq!(ports.media.connections().len(), 0);
    drop(calls);
}
