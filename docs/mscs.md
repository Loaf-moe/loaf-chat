# MSCs

Every MSC the apps use, whether the homeserver must support it, and the
feature that brought it in. Each feature's spec adds its rows.

| MSC | What for | Homeserver | Feature |
|---|---|---|---|
| MSC4186 (Simplified Sliding Sync) | Sync and the room list: `SyncService` and `RoomListService` speak nothing else | Required | Sync and the channel list |

Sign-in uses only stable Matrix: OAuth 2.0 (v1.15), SSO, password and
refresh tokens. The space hierarchy endpoint the channel list reads is
stable Matrix too.
