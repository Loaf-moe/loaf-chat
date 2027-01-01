//! Who in the account's call sends which picture.

use tokio::sync::watch;

use super::identity::MediaIdentity;
use crate::ports::media_engine::MediaPicture;
use crate::session::UserId;

/// What a picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureKind {
    /// Someone's camera.
    Camera,
    /// Someone's screen share.
    Screen {
        /// Whether its sender paused it: it keeps its last picture.
        paused: bool,
    },
}

/// Names a picture to whatever draws it. The media engine makes it and
/// hands out the frames it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PictureId(u64);

impl PictureId {
    /// The number the media engine gave.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for PictureId {
    /// The picture the media engine numbers `id`.
    fn from(id: u64) -> Self {
        Self(id)
    }
}

/// A picture someone in the call sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Who sends it.
    pub user: UserId,
    /// What it shows.
    pub kind: PictureKind,
    /// Names the picture to whatever draws it.
    pub id: PictureId,
    /// Which device sends it.
    pub sender: PictureSender,
}

/// Which device sends a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureSender {
    /// This one.
    ThisDevice,
    /// Another, of this account or of someone else.
    AnotherDevice,
}

/// Who in the account's call sends which picture, as it changes. Pictures
/// replaced before they were read are skipped.
#[derive(Debug)]
pub struct Pictures {
    /// The pictures, as the account's call publishes them.
    pictures: watch::Receiver<Vec<Picture>>,
}

impl Pictures {
    /// The pictures `pictures` receives, the ones it holds now first.
    pub(crate) fn new(mut pictures: watch::Receiver<Vec<Picture>>) -> Self {
        pictures.mark_changed();
        Self { pictures }
    }

    /// The pictures now on the first call; each later call waits for a
    /// change: at most one camera and one screen share for each person in
    /// the call, this device's own included; none outside a call. `None`
    /// once the account has been signed out.
    pub async fn next(&mut self) -> Option<Vec<Picture>> {
        self.pictures.changed().await.ok()?;
        Some(self.pictures.borrow_and_update().clone())
    }
}

/// The pictures the `members` of a call (a user and the identity of one of
/// their devices in it, in the order they joined) send, from what each of
/// the call's connections reported in `per_connection`: for each person at
/// most one camera and one screen share, those of the first of their
/// devices that sends each, in the order of those devices. The camera and
/// the screen share of the device whose identity is `own_identity` are
/// its person's whichever of their devices came first. A picture of someone who isn't
/// in `members` is left out.
pub(crate) fn pictures_of<Reported>(
    members: &[(UserId, MediaIdentity)],
    per_connection: &[Reported],
    own_identity: &MediaIdentity,
) -> Vec<Picture>
where
    Reported: AsRef<[MediaPicture]>,
{
    let mut pictures: Vec<Picture> = Vec::new();
    for (user, identity) in members {
        let sender = if identity == own_identity {
            PictureSender::ThisDevice
        } else {
            PictureSender::AnotherDevice
        };
        for reported in per_connection
            .iter()
            .flat_map(AsRef::as_ref)
            .filter(|picture| picture.identity == identity.as_str())
        {
            let sent = Picture {
                user: user.clone(),
                kind: reported.kind,
                id: reported.id,
                sender,
            };
            match pictures
                .iter_mut()
                .find(|picture| picture.user == *user && picture.kind == reported.kind)
            {
                None => pictures.push(sent),
                Some(first) if sender == PictureSender::ThisDevice => {
                    *first = sent;
                }
                Some(_) => {}
            }
        }
    }
    pictures
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The user `name` on example.org.
    fn user(name: &str) -> UserId {
        UserId::try_from(format!("@{name}:example.org").as_str()).unwrap()
    }

    /// The identity of `name`'s device `device` in the call.
    fn identity(name: &str, device: &str) -> MediaIdentity {
        MediaIdentity::new(&user(name), device)
    }

    /// The device `device` of `name`, as the call has it.
    fn member(name: &str, device: &str) -> (UserId, MediaIdentity) {
        (user(name), identity(name, device))
    }

    /// The picture numbered `id` that the device `device` of `name` sends.
    fn reported(name: &str, device: &str, kind: PictureKind, id: u64) -> MediaPicture {
        MediaPicture {
            identity: identity(name, device).as_str().to_owned(),
            kind,
            id: PictureId::from(id),
        }
    }

    /// The picture numbered `id` of `name`, as the call shows it.
    fn picture(name: &str, kind: PictureKind, id: u64, sender: PictureSender) -> Picture {
        Picture {
            user: user(name),
            kind,
            id: PictureId::from(id),
            sender,
        }
    }

    #[test]
    fn a_person_has_the_camera_and_the_screen_of_their_first_device_that_sends_each() {
        let members = [member("myra", "PHONE"), member("myra", "LAPTOP")];
        let phone_camera_and_both_laptop = [vec![
            reported("myra", "LAPTOP", PictureKind::Camera, 1),
            reported("myra", "LAPTOP", PictureKind::Screen { paused: false }, 2),
            reported("myra", "PHONE", PictureKind::Camera, 3),
        ]];

        let pictures = pictures_of(&members, &phone_camera_and_both_laptop, &identity("carol", "A"));

        assert_eq!(
            pictures,
            [
                picture("myra", PictureKind::Camera, 3, PictureSender::AnotherDevice),
                picture(
                    "myra",
                    PictureKind::Screen { paused: false },
                    2,
                    PictureSender::AnotherDevice
                ),
            ]
        );
    }

    #[test]
    fn this_devices_camera_and_screen_are_its_persons() {
        let members = [member("myra", "PHONE"), member("myra", "LAPTOP")];
        let both_cameras_and_both_screens = [vec![
            reported("myra", "PHONE", PictureKind::Camera, 1),
            reported("myra", "PHONE", PictureKind::Screen { paused: false }, 2),
            reported("myra", "LAPTOP", PictureKind::Camera, 3),
            reported("myra", "LAPTOP", PictureKind::Screen { paused: false }, 4),
        ]];

        let pictures = pictures_of(&members, &both_cameras_and_both_screens, &identity("myra", "LAPTOP"));

        assert_eq!(
            pictures,
            [
                picture("myra", PictureKind::Camera, 3, PictureSender::ThisDevice),
                picture(
                    "myra",
                    PictureKind::Screen { paused: false },
                    4,
                    PictureSender::ThisDevice
                ),
            ]
        );
    }

    #[test]
    fn pictures_from_every_connection_are_in_join_order() {
        let members = [member("carol", "A"), member("myra", "B"), member("dave", "C")];
        let two_connections = [
            vec![reported("myra", "B", PictureKind::Camera, 1)],
            vec![
                reported("dave", "C", PictureKind::Camera, 2),
                reported("carol", "A", PictureKind::Camera, 3),
            ],
        ];

        let pictures = pictures_of(&members, &two_connections, &identity("carol", "A"));

        assert_eq!(
            pictures,
            [
                picture("carol", PictureKind::Camera, 3, PictureSender::ThisDevice),
                picture("myra", PictureKind::Camera, 1, PictureSender::AnotherDevice),
                picture("dave", PictureKind::Camera, 2, PictureSender::AnotherDevice),
            ]
        );
    }

    #[test]
    fn a_picture_of_someone_outside_the_call_is_left_out() {
        let members = [member("myra", "PHONE")];
        let a_stranger = [vec![reported("dave", "X", PictureKind::Camera, 1)]];

        assert_eq!(pictures_of(&members, &a_stranger, &identity("myra", "PHONE")), []);
    }
}
