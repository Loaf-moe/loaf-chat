//! After sign-in: the first sync, then the rail, the channel column and the
//! profile card, following what the account's sync brings in.

use gpui::TestAppContext;
use loaf_core::test_support::SyncedRoom;
use loaf_desktop::Bridge;

use crate::support::{Homeserver, Ports, open_app, sign_in, wait_until};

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
